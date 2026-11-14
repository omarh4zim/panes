// Line icons on a 24 px grid, drawn for Panes (stroke = currentColor).
import { html } from './vendor/preact-htm.js';

const P = {
  overview: '<path d="M4 10.4 12 4l8 6.4V19a1 1 0 0 1-1 1h-4.5v-5.5h-5V20H5a1 1 0 0 1-1-1z"/>',
  splits: '<rect x="3" y="5" width="18" height="14" rx="2.6"/><path d="M12 5v14"/>',
  columns3: '<rect x="3" y="5" width="18" height="14" rx="2.6"/><path d="M9 5v14M15 5v14"/>',
  rows: '<rect x="3" y="4" width="18" height="16" rx="2.6"/><path d="M3 12h18"/>',
  grid: '<rect x="3" y="4" width="18" height="16" rx="2.6"/><path d="M12 4v16M3 12h18"/>',
  custom: '<rect x="3" y="4" width="18" height="16" rx="2.6"/><path d="M14.5 4v16M3 11h11.5"/>',
  display: '<rect x="3" y="4" width="18" height="12.5" rx="2.2"/><path d="M9 20h6M12 16.5V20"/>',
  chip: '<rect x="6" y="6" width="12" height="12" rx="2.2"/><rect x="9.5" y="9.5" width="5" height="5" rx="1"/><path d="M9 2.8v3.2M15 2.8v3.2M9 18v3.2M15 18v3.2M2.8 9H6M2.8 15H6M18 9h3.2M18 15h3.2"/>',
  command: '<path d="M9 9V6.6A2.4 2.4 0 1 0 6.6 9H9zm0 0h6m-6 0v6m6-6V6.6A2.4 2.4 0 1 1 17.4 9H15zm0 0v6m0 0h2.4a2.4 2.4 0 1 1-2.4 2.4V15zm0 0H9m0 0v2.4A2.4 2.4 0 1 1 6.6 15H9z"/>',
  sliders: '<path d="M4 7h9M19 7h1M4 17h3M13 17h7"/><circle cx="16" cy="7" r="2.4"/><circle cx="10" cy="17" r="2.4"/>',
  info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5.2M12 7.8h.01"/>',
  help: '<circle cx="12" cy="12" r="9"/><path d="M9.6 9.6a2.5 2.5 0 1 1 3.4 2.3c-.6.3-1 .8-1 1.5v.3M12 16.8h.01"/>',
  power: '<path d="M12 3.2v8.3"/><path d="M6.4 6.6a8 8 0 1 0 11.2 0"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  chevronRight: '<path d="m9.5 5.5 6.5 6.5-6.5 6.5"/>',
  chevronLeft: '<path d="M14.5 5.5 8 12l6.5 6.5"/>',
  chevronDown: '<path d="m6 9.5 6 6 6-6"/>',
  check: '<path d="m5 12.6 4.4 4.4L19 7.4"/>',
  checkCircle: '<circle cx="12" cy="12" r="9"/><path d="m8.2 12.3 2.6 2.6 5-5.2"/>',
  xmark: '<path d="M6.5 6.5l11 11M17.5 6.5l-11 11"/>',
  trash: '<path d="M4 7h16M9.8 7V4.6h4.4V7M6.4 7l1 12.4A1.6 1.6 0 0 0 9 21h6a1.6 1.6 0 0 0 1.6-1.6l1-12.4"/>',
  rotate: '<path d="M19.6 12a7.6 7.6 0 0 1-13.4 4.9M4.4 12a7.6 7.6 0 0 1 13.4-4.9"/><path d="M18.2 3.4v3.9h-3.9M5.8 20.6v-3.9h3.9"/>',
  star: '<path d="m12 3.6 2.55 5.2 5.75.84-4.15 4.04.98 5.7L12 16.7l-5.13 2.68.98-5.7L3.7 9.64l5.75-.84z"/>',
  bolt: '<path d="M13.2 2.8 5.2 13.4h6.1l-1 7.8 8.5-11h-6.2z"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7.2V12l3.2 2"/>',
  folder: '<path d="M3 7.6A2.4 2.4 0 0 1 5.4 5.2H9l2 2.4h7.6A2.4 2.4 0 0 1 21 10v6.4a2.4 2.4 0 0 1-2.4 2.4H5.4A2.4 2.4 0 0 1 3 16.4z"/>',
  doc: '<path d="M7 3.2h7l5 5V19a1.8 1.8 0 0 1-1.8 1.8H7A1.8 1.8 0 0 1 5.2 19V5A1.8 1.8 0 0 1 7 3.2z"/><path d="M14 3.2v5h5M8.8 13h6.4M8.8 16.6h4"/>',
  external: '<path d="M7 17 17 7M9 7h8v8"/>',
  copy: '<rect x="8.4" y="8.4" width="11.6" height="11.6" rx="2.2"/><path d="M15.6 8.4V6.2A2.2 2.2 0 0 0 13.4 4H6.2A2.2 2.2 0 0 0 4 6.2v7.2a2.2 2.2 0 0 0 2.2 2.2h2.2"/>',
  warning: '<path d="M10.3 4.6 2.9 17.8A2 2 0 0 0 4.6 20.8h14.8a2 2 0 0 0 1.7-3L13.7 4.6a2 2 0 0 0-3.4 0z"/><path d="M12 9.6v4.2M12 17h.01"/>',
  sparkles: '<path d="M11 3.5 12.7 8l4.5 1.7-4.5 1.7L11 15.9 9.3 11.4 4.8 9.7 9.3 8z"/><path d="m18 14.6.8 2 2 .8-2 .8-.8 2-.8-2-2-.8 2-.8z"/>',
  download: '<path d="M12 4v11M7.4 10.6 12 15.2l4.6-4.6M5 19.8h14"/>',
  refresh: '<path d="M19.6 12a7.6 7.6 0 1 1-2.2-5.4"/><path d="M19.6 4.2v4.5h-4.5"/>',
  keyboard: '<rect x="2.6" y="6" width="18.8" height="12" rx="2.2"/><path d="M6.4 10h.01M9.8 10h.01M13.2 10h.01M16.6 10h.01M7.6 14h8.8"/>',
  pencil: '<path d="M15.4 4.6a2.2 2.2 0 0 1 3.1 3.1L8.2 18l-4.3 1.2L5.1 15z"/>',
  wave: '<path d="M3 12h2.4l2.4-6 4 12 3-9 2 3H21"/>',
  heart: '<path d="M12 20s-7.6-4.6-8.8-9.4C2.4 7.2 4.6 4.6 7.6 4.6c1.9 0 3.4 1 4.4 2.6 1-1.6 2.5-2.6 4.4-2.6 3 0 5.2 2.6 4.4 6C19.6 15.4 12 20 12 20z"/>',
  lock: '<rect x="5" y="10.5" width="14" height="10" rx="2.2"/><path d="M8.2 10.5V8a3.8 3.8 0 0 1 7.6 0v2.5"/>',
  dots: '<path d="M6 12h.01M12 12h.01M18 12h.01"/>',
};

const FILLED = {
  play: '<path d="M8.4 5.6c0-.8.9-1.3 1.6-.9l9.2 5.6c.7.4.7 1.4 0 1.8L10 17.7c-.7.4-1.6-.1-1.6-.9z"/>',
  stop: '<rect x="6.6" y="6.6" width="10.8" height="10.8" rx="2.4"/>',
  starFill: '<path d="m12 3.6 2.55 5.2 5.75.84-4.15 4.04.98 5.7L12 16.7l-5.13 2.68.98-5.7L3.7 9.64l5.75-.84z"/>',
};

export function Icon({ name, size = 20, stroke = 1.9, class: cls = '' }) {
  if (FILLED[name]) {
    return html`<svg class=${'icon ' + cls} width=${size} height=${size} viewBox="0 0 24 24"
      fill="currentColor" aria-hidden="true" dangerouslySetInnerHTML=${{ __html: FILLED[name] }}></svg>`;
  }
  return html`<svg class=${'icon ' + cls} width=${size} height=${size} viewBox="0 0 24 24" fill="none"
    stroke="currentColor" stroke-width=${stroke} stroke-linecap="round" stroke-linejoin="round"
    aria-hidden="true" dangerouslySetInnerHTML=${{ __html: P[name] || P.dots }}></svg>`;
}

// The Panes mark: three panes of glass (used in the rail and on About).
export function Logo({ size = 28 }) {
  return html`<img class="logo" src="logo.svg" width=${size} height=${size} alt="" draggable="false" />`;
}
