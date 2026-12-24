// Smaller pages: trash, notifications and settings. Also the tag dialog.
import { button, confirmDialog, dialog, empty, formatAgo, h, icon, iconButton, snack } from './dom.js';
import { call, saveSetting, state, TAG_COLORS } from './state.js';
import { go, refresh } from './main.js';
import { layOut, noteCard } from './notes.js';

export async function trashPage(page) {
  async function draw() {
    const notes = await call('get_trash');
    const act = async (command, id) => { await call(command, { id }); await refresh(); };
    const actions = (note) => [
      iconButton('restore', 'Restore', async () => { await act('restore_note', note.id); snack('Restored.'); }),
      iconButton('trash', 'Delete permanently', async () => {
        const name = note.title ? `"${note.title}"` : 'This note';
        if (await confirmDialog('Delete permanently?', `${name} and its files will be gone for good.`, 'Delete')) await act('delete_note', note.id);
      }),
    ];
    const emptyAll = async () => {
      const text = `${notes.length === 1 ? 'One note' : `${notes.length} notes`} and all their files will be gone for good.`;
      if (!(await confirmDialog('Empty the trash?', text, 'Empty trash'))) return;
      await call('empty_trash');
      await refresh();
    };
    const list = h('div');
    page.replaceChildren(
      h('div', { class: 'page-head' }, h('h1', {}, 'Trash'), notes.length > 0 && button('Empty trash', emptyAll, { kind: 'danger', icon: 'trash' })), list);
    if (notes.length) layOut(list, notes.map((note) => noteCard(note, actions(note))), list.clientWidth);
    else list.append(empty('trash', 'The trash is empty', 'Notes you delete can be restored from here.'));
  }
  await draw();
  return { refresh: draw };
}

export async function notificationsPage(page) {
  async function draw() {
    const items = await call('get_notifications');
    const act = async (command, args) => { await call(command, args); await refresh(); };
    const row = (item) =>
      h('div', { class: `row ${item.isRead ? '' : 'unread'}` },
        icon(item.kind === 'deadline' ? 'clock' : 'bell'),
        h('button', { class: 'grow', disabled: !item.noteId && item.isRead, onclick: () => openItem(item, act) },
          h('strong', {}, item.title), h('span', {}, item.body), h('span', { class: 'subtitle' }, formatAgo(item.createdAt))),
        !item.isRead && iconButton('check', 'Mark as read', () => act('mark_read', { id: item.id })),
        iconButton('close', 'Delete', () => act('delete_notification', { id: item.id })));
    page.replaceChildren(h('div', { class: 'narrow' },
      h('div', { class: 'page-head' }, h('h1', {}, 'Notifications'),
        items.some((item) => !item.isRead) && button('Mark all as read', () => act('mark_read', { id: null }), { icon: 'check' })),
      items.length ? h('div', { class: 'list' }, items.map(row))
        : empty('bell', 'No notifications', 'Reminders and passed deadlines show up here.')));
  }
  await draw();
  return { refresh: draw };
}

async function openItem(item, act) {
  await act('mark_read', { id: item.id });
  if (!item.noteId) return snack('This note was deleted.');
  const note = await call('get_note', { id: item.noteId });
  if (note.isDeleted) snack('This note is in the trash.');
  go(note.isDeleted ? 'trash' : 'editor', { id: item.noteId });
}

export async function settingsPage(page) {
  const autostart = await call('get_autostart');
  const setting = (title, text, control) =>
    h('div', { class: 'setting' }, h('div', {}, h('strong', {}, title), h('div', { class: 'subtitle' }, text)), control);
  const toggle = (label, checked, save) => {
    const input = h('input', { type: 'checkbox', class: 'switch', role: 'switch', checked, 'aria-label': label });
    input.addEventListener('change', () => save(input.checked).catch(() => { input.checked = !input.checked; }));
    return input;
  };
  const theme = state.settings.theme ?? 'system';
  const themes = h('div', { class: 'segments' }, ['system', 'light', 'dark'].map((name) =>
    h('button', { 'aria-pressed': String(name === theme), onclick: async (event) => {
      for (const other of themes.children) other.setAttribute('aria-pressed', String(other === event.currentTarget));
      await saveSetting('theme', name);
    } }, name[0].toUpperCase() + name.slice(1))));

  page.append(h('div', { class: 'narrow' },
    h('div', { class: 'page-head' }, h('h1', {}, 'Settings')),
    h('div', { class: 'list' },
      setting('Theme', 'System follows the Windows setting.', themes),
      setting('Keep running when closed', 'The app moves to the tray, so reminders still arrive.',
        toggle('Keep running when closed', state.settings.closeToTray !== 'false', (on) => saveSetting('closeToTray', on))),
      setting('Start with Windows', 'Starts in the tray when you sign in.',
        toggle('Start with Windows', autostart, (enabled) => call('set_autostart', { enabled }))))));
}

/** Creates or edits a tag. Resolves with its id, or with nothing if cancelled or deleted. */
export async function tagDialog(tag) {
  let color = tag?.color ?? TAG_COLORS[state.tags.length % TAG_COLORS.length];
  const id = await dialog((close) => {
    const name = h('input', { class: 'field', placeholder: 'Name', 'aria-label': 'Name', value: tag?.name ?? '', maxLength: 50, autofocus: true });
    const error = h('div', { class: 'error', role: 'alert' });
    const swatches = h('div', { class: 'swatches' }, TAG_COLORS.map((value) =>
      h('button', { type: 'button', color: value, 'aria-label': `Color ${value}`, 'aria-pressed': String(value === color), onclick: (event) => {
        color = value;
        for (const other of swatches.children) other.setAttribute('aria-pressed', String(other === event.currentTarget));
      } })));
    const save = async (event) => {
      event.preventDefault();
      try {
        close(await window.__TAURI__.core.invoke('save_tag', { id: tag?.id ?? null, name: name.value, color }));
      } catch (message) {
        error.textContent = message;
        name.focus();
      }
    };
    const remove = async () => {
      if (!(await confirmDialog(`Delete the tag "${tag.name}"?`, 'It is taken off all notes. The notes stay.', 'Delete'))) return;
      await call('delete_tag', { id: tag.id });
      close();
    };
    return [h('form', { onsubmit: save },
      h('h3', {}, tag ? 'Edit tag' : 'New tag'), name, swatches, error,
      h('div', { class: 'dialog-actions' },
        tag && button('Delete', remove, { kind: 'danger' }),
        button('Cancel', () => close()),
        h('button', { class: 'button primary', type: 'submit' }, tag ? 'Save' : 'Create')))];
  });
  await refresh();
  return id;
}
