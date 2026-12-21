const linkPattern = /\b(https?:\/\/[^\s<>"']*[^\s<>"'.,;:!?)\]])([)\]]*)/gi

/** Keep balanced closers in article links and IPv6 hosts, but leave prose punctuation outside. */
function completeLink(url: string, closers: string) {
  if (!closers) return url
  let round = 0,
    square = 0
  for (const char of url) {
    if (char === '(') round++
    if (char === '[') square++
    if (char === ')' && round) round--
    if (char === ']' && square) square--
  }
  for (const char of closers) {
    if (char === ')') round--
    else square--
    if (round < 0 || square < 0) break
    url += char
  }
  return url
}

const escapeHtml = (value: string) =>
  value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;')

/** Plain email text keeps its line breaks and spacing, with clickable web addresses. */
export function plainTextHtml(value: string): string {
  let html = '',
    end = 0
  for (const match of value.matchAll(linkPattern)) {
    const link = completeLink(match[1], match[2])
    const url = escapeHtml(link)
    html += escapeHtml(value.slice(end, match.index)) + '<a href="' + url + '">' + url + '</a>'
    end = match.index + link.length
  }
  return '<div style="white-space:pre-wrap">' + html + escapeHtml(value.slice(end)) + '</div>'
}
