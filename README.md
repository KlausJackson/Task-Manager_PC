# Task Manager for Windows

Notes, tasks and reminders in a small desktop app. Everything stays on your PC: no account, no server.

This is the desktop sibling of [Task-Manager](https://github.com/KlausJackson/Task-Manager), a REST API with accounts and shared groups. This version keeps the personal features. Its groups are folders for your own notes.

("Task" as in to-do. It does not manage operating system processes.)

**Stack:** Rust, [egui](https://github.com/emilk/egui), SQLite. There is no browser engine inside, and the window is drawn by the CPU without loading a graphics driver, which keeps memory use low.

## What it does

- **Notes** made of text and tasks, saved while you type. Select, copy, convert and move lines of both kinds together
- **Pin** notes to the top
- **Groups** keep related notes together and out of the main list
- Colored **tags** for notes and groups. Drag a card onto a tag in the sidebar to add it
- **Search** in titles and tasks, also inside groups. Filter by priority or deadline, sort by edit time, creation time, title, priority or deadline
- **Windows notifications** for reminders and passed deadlines. Click one to open its note
- **File attachments**, by button or drag and drop
- **Trash** with restore and permanent deletion
- **Light and dark**, and [themes](#themes) from JSON files with their own colors, font and background
- Tray icon, optional start with Windows

## Themes

Open **Settings**, press **Import** next to **Theme** and choose one or more JSON files. The folder [`themes`](themes) has ten to start with. Each picture shows the notes and the groups; click it to see it larger.

| | |
| --- | --- |
| [![Aurora](previews/aurora.webp)](previews/aurora.webp)<br>**Aurora**<br>Northern lights over dark hills. For light and dark | [![City Rain](previews/city-rain.webp)](previews/city-rain.webp)<br>**City Rain**<br>A skyline at night with lit windows, in the rain |
| [![Cyber Grid](previews/cyber-grid.webp)](previews/cyber-grid.webp)<br>**Cyber Grid**<br>A dark terminal: a grid, sharp corners and a typewriter font | [![Deep Sea](previews/deep-sea.webp)](previews/deep-sea.webp)<br>**Deep Sea**<br>Sunbeams, bubbles and seaweed |
| [![Galaxy](previews/galaxy.webp)](previews/galaxy.webp)<br>**Galaxy**<br>A galaxy with two arms among the stars | [![Neon Glass](previews/neon-glass.webp)](previews/neon-glass.webp)<br>**Neon Glass**<br>Cold neon waves, with the desktop showing through |
| [![Neon Mica](previews/neon-mica.webp)](previews/neon-mica.webp)<br>**Neon Mica**<br>A striped evening sun in warm neon, on Mica | [![Paper](previews/paper.webp)](previews/paper.webp)<br>**Paper**<br>Quiet and light: a ruled page and a book font |
| [![Pop Art](previews/pop-art.webp)](previews/pop-art.webp)<br>**Pop Art**<br>A printed comic with thick lines and halftone dots | [![Sakura](previews/sakura.webp)](previews/sakura.webp)<br>**Sakura**<br>Mount Fuji and a cherry branch. Light |

Neon Glass, Neon Mica and Aurora let the desktop or the wallpaper shine through, which the pictures cannot show. Mica and acrylic need Windows 11 22H2. Elsewhere the same colors are solid.

**Make your own:** copy a file, change it and import it again. A theme with the same `name` replaces the old one. Every part is optional, so this is a complete theme:

```json
{ "name": "Lime", "colors": { "accent": "#a4ff3d" } }
```

| Part | |
| --- | --- |
| `mode` | `dark` or `light` if the theme only works that way |
| `font` | Name of an installed font, or a list: the first one that is installed is used |
| `window` | `{ "material": "mica" }`: what shows through see-through colors. `solid`, `clear`, `mica`, `mica-alt` or `acrylic` |
| `sizes` | `radius` of round corners, normally 12. The size of text is in the settings |
| `colors` | `bg`, `raised` (cards, menus), `panel` (sidebar), `window` (behind the pages), `hover`, `line`, `text`, `dim`, `accent`, `accent-text`, `on-accent`, `danger`. Colors inside `light` or `dark` count only in that mode |
| `effects` | A picture behind the pages, drawn from formulas |

Colors are `#rgb`, `#rrggbb` or `#rrggbbaa`, where the last two digits say how solid it is. `window` can also be a gradient: `{ "angle": 150, "stops": ["#1a0a3a", ["#07122a", 0.4], "#35083a"] }`.

The format is the one of Music Player, so a theme for one can be imported into the other. In `effects`, this app uses the place `window` with the shapes `area`, `line`, `dots` and `bars`. It draws them once and they do not move, so a theme costs no processor time while the app is open. A mistake in a file is reported with the place where it is, and the old theme stays.

## Run it

You need [Rust](https://rustup.rs) with the MSVC toolchain.

```bash
cargo run --release -p task-manager
```

The finished program is the single file `target/release/task-manager.exe`. Move it to a permanent place before turning on "Start with Windows", because Windows remembers its path.

## Reminders need the app to run

Closing the window moves the app to the tray, where it sleeps until the next reminder or deadline. The window and everything it needs are unloaded there. After you quit it, nothing can remind you. Anything you missed is shown at the next start.

## Keyboard

| Keys | Action |
| --- | --- |
| `Ctrl+N` / `Ctrl+F` | New note / search |
| `Esc` | Back to the list |
| `Ctrl +` / `Ctrl −` / `Ctrl+0` | Larger, smaller or normal font size, which is also in the settings |
| `Ctrl+L` | Turn the selected lines into tasks, or back into text |
| `Enter` in a task | Next task. On an empty task: back to text |
| `Shift+Enter` in a task | New line |
| `Backspace` at the start of a task | Turn it into text |
| `Alt+↑` / `Alt+↓` | Move the selected lines. The dots in front of a line do the same with the mouse |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |

## Code

| Folder | What it is |
| --- | --- |
| `core/` | Data, rules and SQLite storage, with tests. Knows nothing about windows |
| `app/src/` | The program: window, tray, reminders (`shell.rs`), toasts, and `raster.rs`, which draws only the parts of the window that changed |
| `app/src/look/` | Reads theme files and paints the picture behind the window |
| `app/src/ui/` | The interface. `tests.rs` uses it like a person would, without a window |

```bash
cargo test
```

## Your data

Notes are in `%APPDATA%\com.klausjackson.taskmanager`: the database `tasks.db`, a folder with attached files and one with imported themes. They are not encrypted. To make a backup, quit the app and copy the folder. Set the environment variable `TASK_MANAGER_DATA` to use a different folder.
