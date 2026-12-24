// The list of notes: search, sorting, grouping and cards.
import { button, empty, formatAgo, formatDue, h, icon, iconButton, menuItem, popover, snack, startOfDay } from './dom.js';
import { call, PRIORITIES, saveSetting, state, tagById } from './state.js';
import { go, refresh } from './main.js';

const PAGE_SIZE = 60;
const MAX_BLOCKS = 7;

const SORTS = [
  ['editedAt', 'Last edited', false],
  ['createdAt', 'Created', false],
  ['title', 'Title', true],
  ['priority', 'Priority', false],
  ['deadline', 'Deadline', true],
];
const GROUPS = [['none', 'No groups'], ['tag', 'Tag'], ['priority', 'Priority'], ['deadline', 'Deadline']];

export async function notesPage(page) {
  let limit = PAGE_SIZE;
  let request = 0;
  let notes = [];
  let timer;

  const title = h('h1');
  const subtitle = h('div', { class: 'subtitle' });
  const results = h('div');
  const search = h('input', { type: 'search', placeholder: 'Search notes and tasks', 'aria-label': 'Search', value: state.keywords, maxLength: 200, spellcheck: false });
  search.addEventListener('input', () => {
    state.keywords = search.value;
    clearTimeout(timer);
    timer = setTimeout(() => { limit = PAGE_SIZE; load(); }, 120);
  });
  const sortButton = button('', () => sortMenu(sortButton, load));
  const groupButton = button('', () => groupMenu(groupButton, draw));

  page.append(
    h('div', { class: 'page-head' }, h('div', {}, title, subtitle)),
    h('div', { class: 'toolbar' }, h('label', { class: 'search' }, icon('search'), search), groupButton, sortButton),
    results,
  );

  async function load() {
    const mine = ++request;
    const { field, ascending } = currentSort();
    const query = { keywords: state.keywords, tagIds: state.tagId ? [state.tagId] : [], sortBy: field, ascending };
    const found = await call('search_notes', { query });
    if (mine !== request) return; // a newer search is on its way
    notes = found;
    draw();
  }

  function draw() {
    title.textContent = tagById(state.tagId)?.name ?? 'Notes';
    subtitle.textContent = `${notes.length} ${notes.length === 1 ? 'note' : 'notes'}`;
    sortButton.replaceChildren(icon('sort'), SORTS.find(([field]) => field === currentSort().field)[1]);
    const groupBy = state.settings.groupBy ?? 'none';
    groupButton.replaceChildren(icon('group'), groupBy === 'none' ? 'Group' : GROUPS.find(([key]) => key === groupBy)[1]);

    if (!notes.length) return results.replaceChildren(emptyList());
    const width = results.clientWidth;
    results.replaceChildren();
    for (const section of split(notes.slice(0, limit), groupBy)) {
      if (section.title) {
        results.append(h('h2', { class: 'section-title' }, section.color && h('span', { class: 'dot', color: section.color }), section.title, h('span', {}, section.notes.length)));
      }
      layOut(results, section.notes.map(noteCard), width);
    }
    if (notes.length > limit) {
      results.append(h('div', { class: 'show-more' }, button(`Show more (${notes.length - limit})`, () => { limit += PAGE_SIZE; draw(); })));
    }
  }

  let columns;
  const observer = new ResizeObserver(() => {
    const next = columnCount(results.clientWidth);
    if (columns !== undefined && next !== columns) draw();
    columns = next;
  });

  await load();
  observer.observe(results);
  return {
    refresh: load,
    leave: () => { observer.disconnect(); clearTimeout(timer); request++; },
  };
}

function emptyList() {
  if (state.keywords.trim()) return empty('search', 'Nothing found', 'Try other words.');
  return empty('note', state.tagId ? 'No notes with this tag' : 'No notes yet', 'Write something down, or make a list of tasks.',
    button('New note', () => go('editor'), { kind: 'primary', icon: 'plus' }));
}

// --------------------------------------------------------- sorting, groups

function currentSort() {
  const [field, , ascending] = SORTS.find(([key]) => key === state.settings.sortBy) ?? SORTS[0];
  const saved = state.settings.sortAscending;
  return { field, ascending: saved === undefined ? ascending : saved === 'true' };
}

function sortMenu(anchor, load) {
  const { field, ascending } = currentSort();
  const choose = async (sortBy, isAscending) => {
    await Promise.all([saveSetting('sortBy', sortBy), saveSetting('sortAscending', isAscending)]);
    load();
  };
  popover(anchor,
    ...SORTS.map(([key, label, preset]) => menuItem(label, () => choose(key, preset), { checked: key === field })),
    h('hr'),
    menuItem('Ascending', () => choose(field, true), { icon: 'up', checked: ascending }),
    menuItem('Descending', () => choose(field, false), { icon: 'down', checked: !ascending }));
}

function groupMenu(anchor, draw) {
  const groupBy = state.settings.groupBy ?? 'none';
  popover(anchor, ...GROUPS.map(([key, label]) =>
    menuItem(label, async () => { await saveSetting('groupBy', key); draw(); }, { checked: key === groupBy })));
}

/** Splits notes into titled sections. A note with several tags appears under each of them. */
function split(notes, groupBy) {
  let sections;
  if (groupBy === 'tag') {
    sections = [
      ...state.tags.map((tag) => ({ title: tag.name, color: tag.color, has: (note) => note.tagIds.includes(tag.id) })),
      { title: 'No tag', has: (note) => !note.tagIds.length },
    ];
  } else if (groupBy === 'priority') {
    sections = Object.entries(PRIORITIES).map(([key, title]) => ({ title, has: (note) => note.priority === key }));
  } else if (groupBy === 'deadline') {
    const between = (from, to) => (note) => note.deadline !== null && note.deadline >= from && note.deadline < to;
    const now = Date.now();
    sections = [
      { title: 'Overdue', has: between(-Infinity, now) },
      { title: 'Today', has: between(now, startOfDay(1)) },
      { title: 'Tomorrow', has: between(startOfDay(1), startOfDay(2)) },
      { title: 'Next 7 days', has: between(startOfDay(2), startOfDay(8)) },
      { title: 'Later', has: between(startOfDay(8), Infinity) },
      { title: 'No deadline', has: (note) => note.deadline === null },
    ];
  } else {
    const pinned = notes.filter((note) => note.isPinned).length;
    if (!pinned || pinned === notes.length) return [{ notes }];
    sections = [
      { title: 'Pinned', has: (note) => note.isPinned },
      { title: 'Others', has: (note) => !note.isPinned },
    ];
  }
  return sections.map((section) => ({ ...section, notes: notes.filter(section.has) })).filter((section) => section.notes.length);
}

// ------------------------------------------------------------------- cards

const columnCount = (width) => Math.max(1, Math.min(5, Math.floor((width + 14) / 274)));

/** Puts every card into the column that is shortest so far. */
export function layOut(parent, cards, width) {
  const columns = Array.from({ length: columnCount(width) }, () => h('div', { class: 'column' }));
  parent.append(h('div', { class: 'columns' }, columns));
  const heights = columns.map(() => 0);
  for (const card of cards) {
    const shortest = heights.indexOf(Math.min(...heights));
    columns[shortest].append(card);
    heights[shortest] += card.offsetHeight + 14;
  }
}

/** `actions` replaces the menu of the card, for example in the trash. */
export function noteCard(note, actions) {
  const inTrash = Array.isArray(actions);
  const open = () => go('editor', { id: note.id });
  const tasks = note.body.filter((block) => block.type === 'checklist');
  const progress = () => `${tasks.filter((task) => task.checked).length}/${tasks.length}`;
  const counter = h('span', { title: 'Finished tasks' }, progress());
  const isLate = note.deadline !== null && note.deadline < Date.now();
  const chip = (className, iconName, text) => h('span', { class: `label-chip ${className}` }, icon(iconName), h('span', {}, text));

  const chips = [
    ...note.tagIds.map(tagById).filter(Boolean).map((tag) =>
      h('span', { class: 'label-chip', color: tag.color }, h('span', { class: 'dot' }), h('span', {}, tag.name))),
    note.priority !== 'none' && chip(note.priority === 'low' ? 'plain' : note.priority, 'flag', PRIORITIES[note.priority]),
    note.deadline !== null && chip(isLate ? 'late' : 'plain', 'clock', formatDue(note.deadline)),
    note.reminder !== null && note.reminder > Date.now() && chip('plain', 'bell', formatDue(note.reminder)),
    note.attachments.length > 0 && chip('plain', 'clip', String(note.attachments.length)),
  ].filter(Boolean);

  const card = h('article', { class: `card ${inTrash ? 'still' : ''}`, tabIndex: inTrash ? -1 : 0, 'aria-label': note.title || 'Untitled' },
    h('div', { class: 'card-title' }, h('span', { class: note.title ? '' : 'untitled' }, note.title || 'Untitled'), note.isPinned && icon('pin')),
    preview(note, inTrash, () => { counter.textContent = progress(); }),
    chips.length > 0 && h('div', { class: 'labels' }, chips),
    h('div', { class: 'card-foot' },
      h('span', {}, formatAgo(note.editedAt)),
      tasks.length > 0 && counter,
      inTrash ? actions : iconButton('more', 'More', (event) => cardMenu(event.currentTarget, note))));

  if (!inTrash) {
    card.addEventListener('click', (event) => { if (!event.target.closest('button, input')) open(); });
    card.addEventListener('keydown', (event) => { if (event.key === 'Enter' && event.target === card) open(); });
    card.addEventListener('contextmenu', () => cardMenu(card.querySelector('.card-foot button'), note));
  }
  return card;
}

function preview(note, readOnly, onToggle) {
  const blocks = note.body.map((block, index) => ({ ...block, index })).filter((block) => block.text.trim());
  if (!blocks.length) return null;
  const rows = blocks.slice(0, MAX_BLOCKS).map((block) => {
    if (block.type === 'text') return h('p', {}, block.text.slice(0, 600));
    const text = h('span', { class: block.checked ? 'checked' : '' }, block.text.slice(0, 300));
    const check = h('input', { type: 'checkbox', checked: block.checked, disabled: readOnly, 'aria-label': block.text.slice(0, 100) });
    check.addEventListener('change', async () => {
      const { checked } = check;
      await call('set_task_checked', { id: note.id, index: block.index, checked }).catch(refresh);
      // Not reloaded: sorted by "last edited", the card would jump away from under the mouse.
      note.body[block.index].checked = checked;
      text.classList.toggle('checked', checked);
      onToggle();
    });
    return h('div', { class: 'task' }, check, text);
  });
  const hidden = blocks.length - MAX_BLOCKS;
  return h('div', { class: 'preview' }, rows, hidden > 0 && h('span', { class: 'more' }, `+ ${hidden} more`));
}

function cardMenu(anchor, note) {
  const act = async (command, args) => { await call(command, { id: note.id, ...args }); await refresh(); };
  popover(anchor,
    menuItem('Open', () => go('editor', { id: note.id }), { icon: 'edit' }),
    menuItem(note.isPinned ? 'Unpin' : 'Pin to top', () => act('set_pinned', { pinned: !note.isPinned }), { icon: 'pin' }),
    h('hr'),
    menuItem('Move to trash', async () => { await act('trash_note'); offerUndo(note.id); }, { icon: 'trash', danger: true }));
}

export function offerUndo(id) {
  snack('Moved to the trash.', { label: 'Undo', run: async () => { await call('restore_note', { id }); await refresh(); } });
}
