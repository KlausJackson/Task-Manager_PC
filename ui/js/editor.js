// One note: title, blocks, tags, dates and files. Saves by itself.
import { button, closeMenu, confirmDialog, formatAgo, formatDue, h, icon, iconButton, menuItem, popover, snack, startOfDay } from './dom.js';
import { call, PRIORITIES, state, tagById } from './state.js';
import { go, refreshSidebar } from './main.js';
import { offerUndo } from './notes.js';
import { tagDialog } from './pages.js';

const SAVE_DELAY = 400;

/** Without an id, starts a new note. It is stored once there is something in it. */
export async function editorPage(page, { id } = {}) {
  const note = id ? await call('get_note', { id }) : {
    id: crypto.randomUUID(), title: '', body: [], isPinned: false, priority: 'none', deadline: null, reminder: null,
    tagIds: state.tagId ? [state.tagId] : [], attachments: [],
  };
  if (!note.body.length) note.body.push({ type: 'text', text: '', checked: false });

  // ---------------------------------------------------------------- saving

  let isStored = Boolean(id);
  let isDirty = false;
  let isGone = false; // moved to the trash, so do not save again
  let timer;
  let saving = Promise.resolve();

  const isBlank = () => !note.title.trim() && !note.body.some((block) => block.text.trim());

  function changed() {
    isDirty = true;
    status.textContent = '';
    clearTimeout(timer);
    timer = setTimeout(() => save().catch(() => {}), SAVE_DELAY);
  }

  /** Runs after the previous save, never next to it. `force` stores even a blank note. */
  function save(force = false) {
    clearTimeout(timer);
    const run = async () => {
      if (isGone || (!isDirty && !force) || (!isStored && !force && isBlank())) return;
      isDirty = false;
      try {
        const { editedAt } = await call('save_note', { note: { ...note, attachments: undefined } });
        isStored = true;
        note.editedAt = editedAt;
        status.textContent = 'Saved';
      } catch (error) {
        isDirty = true;
        status.textContent = 'Not saved';
        throw error;
      }
    };
    saving = saving.catch(() => {}).then(run);
    return saving;
  }

  // ----------------------------------------------------------------- parts

  const status = h('span', { class: 'status', role: 'status' }, note.editedAt ? `Edited ${formatAgo(note.editedAt).toLowerCase()}` : '');
  const pin = iconButton('pin', 'Pin to top', () => { note.isPinned = !note.isPinned; drawPin(); changed(); });
  const pills = h('div', { class: 'pills' });
  const blocks = h('div');
  const files = h('div', { class: 'files' });

  const title = h('textarea', { class: 'title', rows: 1, placeholder: 'Title', 'aria-label': 'Title', value: note.title, maxLength: 500 });
  title.addEventListener('input', () => {
    if (title.value.includes('\n')) title.value = title.value.replace(/\s*\n\s*/g, ' ');
    note.title = title.value;
    changed();
  });
  title.addEventListener('keydown', (event) => {
    if (event.isComposing || (event.key !== 'Enter' && event.key !== 'ArrowDown')) return;
    if (event.key === 'ArrowDown' && title.selectionEnd < title.value.length) return;
    event.preventDefault();
    focusBlock(0, 0);
  });

  function drawPin() {
    pin.classList.toggle('on', note.isPinned);
    pin.title = note.isPinned ? 'Unpin' : 'Pin to top';
    pin.setAttribute('aria-label', pin.title);
    pin.setAttribute('aria-pressed', note.isPinned);
  }

  function drawPills() {
    const pill = (className, label, open, ...content) =>
      h('button', { class: `pill ${className}`, 'aria-label': label, title: label, onclick: (event) => open(event.currentTarget) }, content);
    const isLate = note.deadline !== null && note.deadline < Date.now();
    pills.replaceChildren(
      ...note.tagIds.map(tagById).filter(Boolean).map((tag) =>
        pill('set', 'Tags', tagMenu, h('span', { class: 'dot', color: tag.color }), tag.name)),
      pill('', 'Choose tags', tagMenu, icon('tag'), note.tagIds.length ? 'Edit tags' : 'Add tags'),
      pill(note.priority === 'none' ? '' : `set ${note.priority}`, 'Priority', priorityMenu, icon('flag'), note.priority === 'none' ? 'Priority' : PRIORITIES[note.priority]),
      pill(note.deadline === null ? '' : `set ${isLate ? 'late' : ''}`, 'Deadline', (anchor) => dateMenu(anchor, 'deadline'),
        icon('clock'), note.deadline === null ? 'Deadline' : `Due ${formatDue(note.deadline)}`),
      pill(note.reminder === null ? '' : 'set', 'Reminder', (anchor) => dateMenu(anchor, 'reminder'),
        icon('bell'), note.reminder === null ? 'Remind me' : `Remind ${formatDue(note.reminder)}`),
    );
  }

  const setField = (field, value) => { note[field] = value; drawPills(); changed(); };

  function priorityMenu(anchor) {
    popover(anchor, ...Object.entries(PRIORITIES).map(([key, label]) =>
      menuItem(label, () => setField('priority', key), { checked: note.priority === key })));
  }

  function tagMenu(anchor) {
    const items = state.tags.map((tag) => {
      const item = menuItem(tag.name, () => {
        const isOn = note.tagIds.includes(tag.id);
        note.tagIds = isOn ? note.tagIds.filter((other) => other !== tag.id) : [...note.tagIds, tag.id];
        isOn ? item.lastChild.remove() : item.append(icon('check'));
        changed();
      }, { color: tag.color, checked: note.tagIds.includes(tag.id), keepOpen: true });
      return item;
    });
    const create = menuItem('New tag', async () => {
      const newId = await tagDialog();
      if (newId) setField('tagIds', [...note.tagIds, newId]);
    }, { icon: 'plus' });
    // Redrawn on closing, because that replaces the button the menu belongs to.
    popover(anchor, ...items, items.length > 0 && h('hr'), create)?.addEventListener('toggle', (event) => {
      if (event.newState === 'closed') drawPills();
    });
  }

  function dateMenu(anchor, field) {
    const at = (day, hour) => startOfDay(day) + hour * 3_600_000;
    const presets = field === 'reminder'
      ? [['In 10 minutes', Date.now() + 600_000], ['In 1 hour', Date.now() + 3_600_000], ['This evening', at(0, 19)], ['Tomorrow morning', at(1, 9)], ['Next week', at(7, 9)]]
      : [['Today', at(0, 23)], ['Tomorrow', at(1, 17)], ['Next week', at(7, 17)]];
    // The input shows local time without a zone.
    const local = (ms) => new Date(ms - new Date(ms).getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
    const input = h('input', { class: 'field', type: 'datetime-local', 'aria-label': 'Date and time', max: '2999-12-31T23:59', value: local(note[field] ?? at(1, 9)) });
    const set = () => {
      const value = new Date(input.value).getTime();
      if (Number.isNaN(value) || !input.checkValidity()) return snack('Please enter a complete date and time.');
      if (field === 'reminder' && value <= Date.now()) return snack('A reminder has to be in the future.');
      closeMenu();
      setField(field, value);
    };
    input.addEventListener('keydown', (event) => { if (event.key === 'Enter') set(); });
    popover(anchor,
      ...presets.filter(([, ms]) => ms > Date.now()).map(([label, ms]) => menuItem(label, () => setField(field, ms), { hint: formatDue(ms) })),
      h('hr'),
      h('div', { class: 'custom' }, input, button('Set', set, { kind: 'primary' })),
      note[field] !== null && menuItem('Remove', () => setField(field, null), { icon: 'close', danger: true }));
  }

  // ---------------------------------------------------------------- blocks

  const newBlock = (type, text = '') => ({ type, text, checked: false });

  function drawBlocks() {
    blocks.replaceChildren(...note.body.map(blockRow));
  }

  function focusBlock(index, caret = Infinity) {
    const area = blocks.children[index]?.querySelector('textarea');
    if (!area) return;
    area.focus();
    const position = Math.min(caret, area.value.length);
    area.setSelectionRange(position, position);
  }

  /** Replaces `count` blocks at `index`, then puts the caret somewhere. */
  function splice(index, count, added, focus, caret) {
    note.body.splice(index, count, ...added);
    if (!note.body.length) note.body.push(newBlock('text'));
    drawBlocks();
    focusBlock(Math.min(focus, note.body.length - 1), caret);
    changed();
  }

  function move(index, step) {
    const target = index + step;
    if (target < 0 || target >= note.body.length) return;
    const caret = blocks.children[index].querySelector('textarea').selectionStart;
    const [block] = note.body.splice(index, 1);
    splice(target, 0, [block], target, caret);
  }

  const convert = (index, type) => splice(index, 1, [{ ...note.body[index], type, checked: false }], index);

  function blockRow(block, index) {
    const isTask = block.type === 'checklist';
    const area = h('textarea', { rows: 1, value: block.text, maxLength: 20_000, class: block.checked ? 'checked' : '',
      placeholder: isTask ? 'Task' : note.body.length === 1 ? 'Write something…' : '', 'aria-label': isTask ? 'Task' : 'Text' });
    area.addEventListener('input', () => { block.text = area.value; changed(); });
    area.addEventListener('keydown', (event) => onKey(event, area, block, index));
    area.addEventListener('paste', (event) => {
      // Several pasted lines become several tasks.
      const lines = event.clipboardData.getData('text/plain').split(/\r?\n/).filter((line) => line.trim());
      if (!isTask || lines.length < 2) return;
      event.preventDefault();
      const before = area.value.slice(0, area.selectionStart);
      const after = area.value.slice(area.selectionEnd);
      lines[0] = before + lines[0];
      const caret = lines.at(-1).length;
      lines[lines.length - 1] += after;
      const added = lines.map((line, i) => ({ ...newBlock('checklist', line.slice(0, 20_000)), checked: i === 0 && block.checked }));
      splice(index, 1, added, index + lines.length - 1, caret);
    });

    const check = isTask && h('input', { type: 'checkbox', checked: block.checked, 'aria-label': 'Done' });
    if (check) check.addEventListener('change', () => {
      block.checked = check.checked;
      area.classList.toggle('checked', check.checked);
      changed();
    });
    return h('div', { class: 'block' }, check, area, iconButton('more', 'Block options', (event) => popover(event.currentTarget,
      menuItem(isTask ? 'Turn into text' : 'Turn into task', () => convert(index, isTask ? 'text' : 'checklist'), { icon: isTask ? 'text' : 'task' }),
      index > 0 && menuItem('Move up', () => move(index, -1), { icon: 'up', hint: 'Alt+↑' }),
      index < note.body.length - 1 && menuItem('Move down', () => move(index, 1), { icon: 'down', hint: 'Alt+↓' }),
      h('hr'),
      menuItem('Delete', () => splice(index, 1, [], Math.max(0, index - 1)), { icon: 'trash', danger: true }))));
  }

  function onKey(event, area, block, index) {
    if (event.isComposing) return; // Enter belongs to the input method, for example while typing Vietnamese
    const isTask = block.type === 'checklist';
    const { selectionStart: start, selectionEnd: end, value } = area;
    const handle = (action) => { event.preventDefault(); action(); };

    if (event.altKey && event.key === 'ArrowUp') return handle(() => move(index, -1));
    if (event.altKey && event.key === 'ArrowDown') return handle(() => move(index, 1));
    if (event.key === 'Enter' && isTask && !event.shiftKey) {
      if (!value.trim()) return handle(() => convert(index, 'text'));
      return handle(() => splice(index, 1,
        [{ ...block, text: value.slice(0, start) }, newBlock('checklist', value.slice(end))], index + 1, 0));
    }
    if (event.key === 'Backspace' && start === 0 && end === 0) {
      if (isTask) return handle(() => { convert(index, 'text'); focusBlock(index, 0); });
      if (!value && note.body.length > 1) return handle(() => splice(index, 1, [], Math.max(0, index - 1)));
    }
    if (event.key === 'ArrowUp' && start === 0 && end === 0) handle(() => (index ? focusBlock(index - 1) : title.focus()));
    if (event.key === 'ArrowDown' && start === value.length && index < note.body.length - 1) handle(() => focusBlock(index + 1, 0));
  }

  function addBlock(type) {
    const last = note.body.length - 1;
    // The empty line of a new note is replaced, not kept above the first task.
    if (!note.body[last].text && note.body[last].type === 'text') splice(last, 1, [newBlock(type)], last);
    else splice(last + 1, 0, [newBlock(type)], last + 1);
  }

  // ----------------------------------------------------------------- files

  function drawFiles() {
    files.hidden = !note.attachments.length;
    files.replaceChildren(h('h2', {}, 'Files'), ...note.attachments.map((file) =>
      h('div', { class: 'row' }, icon('clip'),
        h('button', { class: 'grow', title: 'Open', onclick: () => call('open_attachment', { id: file.id }) },
          h('span', { class: 'file-name' }, file.name), h('span', { class: 'subtitle' }, formatSize(file.size))),
        iconButton('close', 'Remove file', async () => {
          if (!(await confirmDialog('Remove this file?', `"${file.name}" will be deleted from the note. The original file stays where it is.`, 'Remove'))) return;
          await call('delete_attachment', { id: file.id });
          note.attachments = note.attachments.filter((other) => other !== file);
          drawFiles();
        }))));
  }

  async function attach(command, args) {
    await save(true); // a file needs a stored note to belong to
    try {
      note.attachments = (await call(command, { noteId: note.id, ...args })).attachments;
    } catch {
      note.attachments = (await call('get_note', { id: note.id })).attachments; // some may have worked
    }
    drawFiles();
  }

  // ------------------------------------------------------------------ page

  const addPill = (name, label, onclick) => h('button', { class: 'pill', onclick }, icon(name), label);
  page.append(h('div', { class: 'editor' },
    h('div', { class: 'editor-bar' },
      iconButton('back', 'Back (Esc)', () => go('notes')), status, pin,
      iconButton('trash', 'Move to trash', async () => {
        await save();
        isGone = true;
        if (isStored) await call('trash_note', { id: note.id }).catch((error) => { isGone = false; throw error; });
        await go('notes');
        if (isStored) offerUndo(note.id);
      })),
    h('div', { class: 'narrow' }, title, pills, blocks,
      h('div', { class: 'add-row' },
        addPill('text', 'Add text', () => addBlock('text')),
        addPill('task', 'Add task', () => addBlock('checklist')),
        addPill('clip', 'Attach file', () => attach('pick_attachments'))),
      files)));
  drawPin();
  drawPills();
  drawBlocks();
  drawFiles();
  if (!id) title.focus();

  const saveNow = () => { if (isDirty) save().then(refreshSidebar, () => {}); };
  window.addEventListener('blur', saveNow);
  return {
    onDrop: (paths) => attach('add_attachments', { paths }),
    refresh: drawPills,
    leave: async () => {
      closeMenu();
      await save();
      window.removeEventListener('blur', saveNow);
    },
  };
}

function formatSize(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB'];
  const power = Math.min(Math.floor(Math.log2(bytes) / 10), units.length);
  return `${(bytes / 1024 ** power).toFixed(1)} ${units[power - 1]}`;
}
