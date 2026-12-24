// Shared state, and the bridge to Rust.
import { snack } from './dom.js';

const { core, event } = window.__TAURI__;

/** Calls a Rust command. Shows the error, then rethrows so that the caller stops. */
export async function call(command, args) {
  try {
    return await core.invoke(command, args);
  } catch (error) {
    snack(String(error));
    throw error;
  }
}

export const on = (name, handler) => event.listen(name, ({ payload }) => handler(payload));

export const state = {
  tags: [],
  unread: 0,
  settings: {},
  tagId: null, // the tag whose notes are shown, or null for all
  keywords: '',
};

export const tagById = (id) => state.tags.find((tag) => tag.id === id);

export const TAG_COLORS = ['#3B8068', '#3F7CAC', '#7566B8', '#B65C8D', '#C65D4B', '#C98A2B', '#7A8B3C', '#6B7280'];

export const PRIORITIES = { high: 'High', medium: 'Medium', low: 'Low', none: 'No priority' };

export async function loadTags() {
  state.tags = await call('get_tags');
  if (!tagById(state.tagId)) state.tagId = null;
}

export async function loadUnread() {
  state.unread = (await call('get_notifications')).filter((item) => !item.isRead).length;
}

export function saveSetting(key, value) {
  state.settings[key] = String(value);
  return call('set_setting', { key, value: String(value) });
}
