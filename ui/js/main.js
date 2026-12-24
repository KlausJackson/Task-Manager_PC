// Starts the app, draws the sidebar and switches between pages.
import { button, h, icon, iconButton, snack } from './dom.js';
import { call, loadTags, loadUnread, on, state } from './state.js';
import { notesPage } from './notes.js';
import { editorPage } from './editor.js';
import { notificationsPage, settingsPage, tagDialog, trashPage } from './pages.js';

const PAGES = { notes: notesPage, editor: editorPage, notifications: notificationsPage, trash: trashPage, settings: settingsPage };
const page = document.getElementById('page');

/** The open page: { name, leave?, refresh?, onDrop? }. `leave` may throw to keep the page open. */
let current = {};
let navigation = Promise.resolve();

/** One at a time, so that a note is always saved before the next page loads. */
export function go(name, params) {
  navigation = navigation.then(() => open(name, params)).catch((error) => console.error(error));
  return navigation;
}

async function open(name, params) {
  await current.leave?.();
  current = { name };
  page.classList.remove('dropping');
  page.replaceChildren();
  page.scrollTop = 0;
  try {
    Object.assign(current, await PAGES[name](page, params));
  } catch (error) {
    if (name === 'notes') throw error;
    return open('notes'); // for example, a note that was just deleted
  }
  await refreshSidebar();
}

export async function refreshSidebar() {
  await Promise.all([loadTags(), loadUnread()]);
  drawSidebar();
}

function drawSidebar() {
  const nav = (name, iconName, label, extra) =>
    h('button', { class: 'nav', 'aria-current': current.name === name && !(name === 'notes' && state.tagId) && 'page',
      onclick: () => { if (name === 'notes') state.tagId = null; go(name); } },
      icon(iconName), h('span', { class: 'label' }, label), extra);

  const tagRow = (tag) =>
    h('button', { class: 'nav', title: 'Right-click to edit', 'aria-current': current.name === 'notes' && state.tagId === tag.id && 'page',
      onclick: () => { state.tagId = tag.id; go('notes'); },
      oncontextmenu: (event) => { event.preventDefault(); tagDialog(tag); } },
      h('span', { class: 'dot', color: tag.color }), h('span', { class: 'label' }, tag.name), h('span', { class: 'count' }, tag.noteCount));

  const sidebar = document.getElementById('sidebar');
  const scroll = sidebar.scrollTop;
  sidebar.replaceChildren(
    button('New note', () => go('editor'), { kind: 'primary', icon: 'plus' }),
    nav('notes', 'note', 'Notes'),
    nav('notifications', 'bell', 'Notifications', state.unread > 0 && h('span', { class: 'badge' }, state.unread > 99 ? '99+' : state.unread)),
    nav('trash', 'trash', 'Trash'),
    h('div', { class: 'side-heading' }, h('h2', {}, 'Tags'), iconButton('plus', 'New tag', () => tagDialog())),
    ...state.tags.map(tagRow),
    state.tags.length ? '' : h('p', { class: 'side-hint' }, 'Tags group your notes and tasks, for example Work or Home.'),
    h('div', { class: 'spacer' }),
    nav('settings', 'settings', 'Settings'),
  );
  sidebar.scrollTop = scroll;
}

/** Redraws whatever is open, after its data changed. */
export async function refresh() {
  await refreshSidebar();
  await current.refresh?.();
}

async function openFromOutside(name, params) {
  document.querySelector('dialog[open]')?.close();
  await go(name, params);
}

document.addEventListener('keydown', (event) => {
  // F5 and printing are browser features that make no sense here.
  if (event.key === 'F5' || (event.ctrlKey && ['r', 'p', 'g', 'j', 'u'].includes(event.key.toLowerCase()))) return event.preventDefault();
  if (document.querySelector('dialog[open], .menu')) return;
  if (event.ctrlKey && event.key.toLowerCase() === 'n') {
    event.preventDefault();
    go('editor');
  } else if (event.ctrlKey && event.key.toLowerCase() === 'f') {
    event.preventDefault();
    const focusSearch = () => document.querySelector('.search input')?.select();
    current.name === 'notes' ? focusSearch() : go('notes').then(focusSearch);
  } else if (event.key === 'Escape' && current.name === 'editor' && !event.isComposing) {
    go('notes');
  }
});
document.addEventListener('contextmenu', (event) => {
  if (!event.target.closest('textarea, input')) event.preventDefault();
});

/** Opens what a toast or the tray menu asked for. Returns whether there was anything. */
async function handleRequest() {
  const request = await call('take_request');
  if (!request) return false;
  if (request.page === 'newNote') await openFromOutside('editor');
  else if (request.page === 'notifications') await openFromOutside('notifications');
  else {
    const note = await call('get_note', { id: request.id });
    if (note.isDeleted) snack('This note is in the trash.');
    await openFromOutside(note.isDeleted ? 'trash' : 'editor', { id: note.id });
  }
  return true;
}

on('notifications-changed', () => refresh());
on('before-close', async () => {
  try {
    await current.leave?.();
  } finally {
    // Still there because the window was opened again: start over, the page was already left.
    if (!(await call('close_window'))) location.reload();
  }
});
on('before-quit', async () => {
  try {
    await current.leave?.();
  } finally {
    call('quit');
  }
});
on('tauri://drag-enter', () => page.classList.toggle('dropping', Boolean(current.onDrop)));
on('tauri://drag-leave', () => page.classList.remove('dropping'));
on('tauri://drag-drop', ({ paths }) => {
  page.classList.remove('dropping');
  if (paths.length) current.onDrop?.(paths);
});

// Keeps "5 minutes ago" and "overdue" true.
setInterval(() => { if (!document.hidden && !document.querySelector('.menu')) current.refresh?.(); }, 60_000);

state.settings = await call('get_settings');
if (!(await handleRequest().catch(() => false))) await go('notes');
// Listening only starts now, so that the first request is not handled twice.
await on('request', handleRequest);
handleRequest();
