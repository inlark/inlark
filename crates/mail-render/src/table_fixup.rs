//! Anonymous table boxes for Blitz, done as a DOM rewrite.
//!
//! CSS wraps anything inside a table, row group or row that is not the expected table part in
//! anonymous rows and cells (CSS 2.1 §17.2.1). Blitz does not yet, and drops that content
//! instead. After styles are computed, this wraps each such run of children in real
//! `display: table-row` / `display: table-cell` elements, so Blitz lays it out like a browser.

use blitz_dom::{BaseDocument, CopyStyleGetters, NodeId, QualName, local_name, ns};
use style::values::specified::box_::{DisplayInside, DisplayOutside};

#[derive(Clone, Copy, PartialEq)]
enum Container {
    Table,
    RowGroup,
    Row,
}

#[derive(PartialEq)]
enum Kind {
    Proper,
    Neutral,
    Stray,
}

fn container(doc: &BaseDocument, id: NodeId) -> Option<Container> {
    let display = doc.get_node(id)?.display_style()?;
    match display.inside() {
        DisplayInside::Table => Some(Container::Table),
        DisplayInside::TableRowGroup
        | DisplayInside::TableHeaderGroup
        | DisplayInside::TableFooterGroup => Some(Container::RowGroup),
        DisplayInside::TableRow => Some(Container::Row),
        _ => None,
    }
}

fn kind(doc: &BaseDocument, parent: Container, id: NodeId) -> Kind {
    let node = doc.get_node(id).unwrap();
    if node.text_data().is_some() {
        return if node.is_whitespace_node() {
            Kind::Neutral
        } else {
            Kind::Stray
        };
    }
    if !node.is_element() {
        return Kind::Neutral;
    }
    let Some(display) = node.display_style() else {
        return Kind::Neutral;
    };
    if display.outside() == DisplayOutside::None {
        return Kind::Neutral;
    }
    if node
        .primary_styles()
        .is_some_and(|s| CopyStyleGetters::clone_position(&**s).is_absolutely_positioned())
    {
        return Kind::Neutral;
    }
    let inside = display.inside();
    let proper = match parent {
        Container::Table => matches!(
            inside,
            DisplayInside::TableRowGroup
                | DisplayInside::TableHeaderGroup
                | DisplayInside::TableFooterGroup
                | DisplayInside::TableRow
                | DisplayInside::TableColumn
                | DisplayInside::TableColumnGroup
                | DisplayInside::Contents
        ),
        Container::RowGroup => matches!(inside, DisplayInside::TableRow | DisplayInside::Contents),
        Container::Row => matches!(inside, DisplayInside::TableCell | DisplayInside::Contents),
    };
    if proper { Kind::Proper } else { Kind::Stray }
}

/// Returns how many runs of children were wrapped. Call after styles are resolved, then
/// resolve again so the new wrappers get styles.
pub fn wrap_stray_table_children(doc: &mut BaseDocument) -> usize {
    // Plan first, mutate after, so the walk never sees half-moved nodes.
    let mut plans: Vec<(Container, Vec<NodeId>)> = Vec::new();
    let mut stack = vec![doc.root_node().id];
    while let Some(id) = stack.pop() {
        let children = doc.get_node(id).unwrap().children.to_vec();
        stack.extend(children.iter().copied());
        let Some(parent) = container(doc, id) else {
            continue;
        };
        // A run starts at a stray child and keeps any neutral children between strays.
        let mut run: Vec<NodeId> = Vec::new();
        let mut pending: Vec<NodeId> = Vec::new();
        for child in children {
            match kind(doc, parent, child) {
                Kind::Stray => {
                    run.append(&mut pending);
                    run.push(child);
                }
                Kind::Neutral => {
                    if !run.is_empty() {
                        pending.push(child)
                    }
                }
                Kind::Proper => {
                    pending.clear();
                    if !run.is_empty() {
                        plans.push((parent, std::mem::take(&mut run)));
                    }
                }
            }
        }
        if !run.is_empty() {
            plans.push((parent, run));
        }
    }

    let count = plans.len();
    let mut m = doc.mutate();
    let div = || QualName::new(None, ns!(html), local_name!("div"));
    for (parent, run) in plans {
        let cell = m.create_element(div(), vec![]);
        m.set_style_property(cell, "display", "table-cell");
        let outer = if parent == Container::Row {
            cell
        } else {
            let row = m.create_element(div(), vec![]);
            m.set_style_property(row, "display", "table-row");
            m.append_children(row, &[cell]);
            row
        };
        m.insert_nodes_before(run[0], &[outer]);
        m.append_children(cell, &run);
    }
    drop(m);
    count
}
