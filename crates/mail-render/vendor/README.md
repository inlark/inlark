# Renderer sources

The seven Blitz packages in this directory come from DioxusLabs/blitz at commit `d7083a933dc3cc0fa2b8d3dc4d9a9d5375ffd2c1`. The workspace manifest lists only the dependencies used by these libraries. The MIT and Apache licenses are included here. The renderer carries inlark's email patches for table sizing, percentage padding and text decoration propagation. The anonymous table box fix lives in the parent library.

The Parley package comes from the crates.io release `parley 0.14.0`. It includes its upstream licenses and one change to prefer a system emoji font for emoji clusters. The Blitz dependencies refer to it by relative path, so the same source is used on every platform.

The separate `stylo_derive 0.25.0` package is distributed under MPL-2.0. Its `ToCss` derive macro explicitly types the field serializer result as `std::fmt::Result`. Without that annotation, function-valued CSS variants fail type inference when GPUI's dependency features are unified. The application workspace selects it using Cargo's `[patch.crates-io]`.
