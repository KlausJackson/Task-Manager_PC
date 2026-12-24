// Small helpers for building the page. Text is always set as text, never parsed as HTML.

const ICONS = {
  note: '<path d="M5 4h14v10l-6 6H5zM19 14h-6v6M9 9h6M9 13h2"/>',
  bell: '<path d="M6 16V11a6 6 0 0 1 12 0v5l1.5 2h-15zM10 21h4"/>',
  trash: '<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/>',
  settings: '<path d="M4 7h9M19 7h1M4 17h1M11 17h9"/><circle cx="16" cy="7" r="2.6"/><circle cx="8" cy="17" r="2.6"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  search: '<circle cx="11" cy="11" r="6"/><path d="m20 20-4.5-4.5"/>',
  sort: '<path d="M8 5v14M4.5 8.500 8 5l3.500 3.500M16 19V5M12.500 15.500 16 19l3.500-3.500"/>',
  group: '<rect x="4" y="4" width="7" height="7" rx="1.500"/><rect x="13" y="4" width="7" height="7" rx="1.500"/><rect x="4" y="13" width="7" height="7" rx="1.500"/><rect x="13" y="13" width="7" height="7" rx="1.500"/>',
  pin: '<path d="M9 4h6l-1 6 3 3v2H7v-2l3-3zM12 15v6"/>',
  more: '<path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="2.800"/>',
  back: '<path d="M19 12H5M11 6l-6 6 6 6"/>',
  tag: '<path d="M4 4h8l8.500 8.500-8 8L4 12zM8.500 8.500h.01"/>',
  flag: '<path d="M6 21V4h12l-3 4.500L18 13H6"/>',
  clock: '<circle cx="12" cy="12" r="8"/><path d="M12 8v4l3 2"/>',
  clip: '<path d="m19 11-7.500 7.500a4.200 4.200 0 0 1-6-6L13 5a2.800 2.800 0 0 1 4 4l-7.500 7.500a1.400 1.400 0 0 1-2-2L14 8"/>',
  text: '<path d="M5 7h14M5 12h14M5 17h8"/>',
  task: '<rect x="4" y="4" width="16" height="16" rx="3"/><path d="m8 12 3 3 5-6"/>',
  check: '<path d="m5 12 5 5 9-10"/>',
  up: '<path d="M12 19V5M6 11l6-6 6 6"/>',
  down: '<path d="M12 5v14M6 13l6 6 6-6"/>',
  close: '<path d="M6 6l12 12M18 6 6 18"/>',
  edit: '<path d="m5 19 1-4L16 5l3 3L9 18z"/>',
  restore: '<path d="M4 5v5h5M4.500 10A8 8 0 1 1 4 13"/>',
};

export function icon(name) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  svg.innerHTML = ICONS[name]; // constants from above only
  return svg;
}

/** h('button', { class: 'pill', onclick }, icon('tag'), 'Tags'). Empty children are skipped. */
export function h(tag, props = {}, ...children) {
  const element = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    if (key === 'color') element.style.setProperty('--tag', value);
    else if (key in element && !key.startsWith('aria')) element[key] = value;
    else element.setAttribute(key, value === true ? '' : value);
  }
  if (props.class) element.className = props.class;
  element.append(...children.flat().filter((child) => child !== null && child !== undefined && child !== false));
  return element;
}

export const iconButton = (name, label, onclick, className = '') =>
  h('button', { class: `icon-button ${className}`, title: label, 'aria-label': label, onclick }, icon(name));

export const button = (label, onclick, { kind = '', icon: name } = {}) =>
  h('button', { class: `button ${kind}`, type: 'button', onclick }, name && icon(name), label);

export const empty = (name, title, text, action) =>
  h('div', { class: 'empty' }, icon(name), h('strong', {}, title), text && h('span', {}, text), action);

// ------------------------------------------------------------------- menus

let openMenu;
export const closeMenu = () => openMenu?.hidePopover();

/** Shows elements in a popover next to `anchor`. Escape and clicks outside close it. */
export function popover(anchor, ...content) {
  // Clicking the anchor again closes the menu first ("light dismiss"), so do not reopen it.
  if (anchor.dataset.justClosed) return;
  const menu = h('div', { class: 'menu', popover: 'auto' }, ...content);
  document.body.append(menu);
  menu.addEventListener('toggle', (event) => {
    if (event.newState !== 'closed') return;
    if (menu.contains(document.activeElement)) anchor.focus();
    menu.remove();
    anchor.removeAttribute('aria-expanded');
    anchor.dataset.justClosed = 'true';
    setTimeout(() => delete anchor.dataset.justClosed, 120);
  });
  menu.addEventListener('keydown', (event) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (!step || event.target.tagName === 'INPUT') return;
    event.preventDefault();
    const items = [...menu.querySelectorAll('.menu-item')];
    items.at((items.indexOf(document.activeElement) + step) % items.length)?.focus();
  });
  menu.showPopover();
  openMenu = menu;
  anchor.setAttribute('aria-expanded', 'true');

  const from = anchor.getBoundingClientRect();
  const size = menu.getBoundingClientRect();
  const left = from.left + size.width > innerWidth - 8 ? from.right - size.width : from.left;
  const top = from.bottom + 4 + size.height > innerHeight - 8 ? from.top - size.height - 4 : from.bottom + 4;
  menu.style.left = `${Math.max(8, left)}px`;
  menu.style.top = `${Math.max(8, top)}px`;
  menu.querySelector('.menu-item')?.focus({ focusVisible: false });
  return menu;
}

/** `checked`: undefined for a plain item, otherwise shows whether it is chosen. */
export function menuItem(label, onclick, { icon: name, color, hint, danger, checked, keepOpen } = {}) {
  return h(
    'button',
    {
      class: `menu-item ${danger ? 'danger' : ''}`,
      onclick: (event) => {
        if (!keepOpen) closeMenu();
        onclick(event);
      },
    },
    name && icon(name),
    color && h('span', { class: 'dot', color }),
    h('span', { class: 'grow' }, label),
    hint && h('small', {}, hint),
    checked && icon('check'),
  );
}

// ----------------------------------------------------------------- dialogs

/** `build(close)` returns the content. Resolves with what `close` was called with. */
export function dialog(build) {
  return new Promise((resolve) => {
    let result;
    const element = h('dialog');
    element.append(...build((value) => { result = value; element.close(); }));
    element.addEventListener('close', () => { element.remove(); resolve(result); });
    document.body.append(element);
    element.showModal();
  });
}

export const confirmDialog = (title, text, action) =>
  dialog((close) => [
    h('h3', {}, title),
    h('p', {}, text),
    h('div', { class: 'dialog-actions' },
      button('Cancel', () => close(false)),
      button(action, () => close(true), { kind: 'danger' })),
  ]);

let snackTimer;
export function snack(message, action) {
  const bar = document.getElementById('snackbar');
  const hide = () => bar.classList.remove('visible');
  bar.replaceChildren(message, ...(action ? [h('button', { onclick: () => { hide(); action.run(); } }, action.label)] : []));
  bar.classList.add('visible');
  clearTimeout(snackTimer);
  snackTimer = setTimeout(hide, action ? 7000 : 4000);
}

// ------------------------------------------------------------------- dates

const format = (options) => new Intl.DateTimeFormat('en-GB', options);
const TIME = format({ hour: '2-digit', minute: '2-digit' });
const DAY = format({ weekday: 'short', day: 'numeric', month: 'short' });
const DAY_AND_YEAR = format({ day: 'numeric', month: 'short', year: 'numeric' });

/** Midnight of today, or of a day some days away. */
export function startOfDay(offset = 0) {
  const date = new Date();
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() + offset).getTime();
}

/** "Today 17:00", "Tomorrow 09:00", "Mon, 28 Dec 09:00" */
export function formatDue(ms) {
  const names = { '-1': 'Yesterday', 0: 'Today', 1: 'Tomorrow' };
  const offset = [-1, 0, 1].find((day) => ms >= startOfDay(day) && ms < startOfDay(day + 1));
  const isThisYear = new Date(ms).getFullYear() === new Date().getFullYear();
  return `${names[offset] ?? (isThisYear ? DAY : DAY_AND_YEAR).format(ms)} ${TIME.format(ms)}`;
}

export function formatAgo(ms) {
  const minutes = Math.floor((Date.now() - ms) / 60_000);
  const count = (n, unit) => `${n} ${unit}${n === 1 ? '' : 's'} ago`;
  if (minutes < 1) return 'Just now';
  if (minutes < 60) return count(minutes, 'minute');
  if (minutes < 24 * 60) return count(Math.floor(minutes / 60), 'hour');
  if (minutes < 7 * 24 * 60) return count(Math.floor(minutes / 1440), 'day');
  return DAY_AND_YEAR.format(ms);
}
