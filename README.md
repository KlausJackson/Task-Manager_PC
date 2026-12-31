# Task Manager for Windows

Notes, tasks and reminders in a small desktop app. Everything stays on your PC unless you connect it to something yourself: no account, no server.

This is the desktop sibling of [Task-Manager](https://github.com/KlausJackson/Task-Manager), a REST API with accounts and shared groups. This version keeps the personal features. Its groups are folders for your own notes.

("Task" as in to-do. It does not manage operating system processes.)

**Stack:** Rust, [egui](https://github.com/emilk/egui), SQLite. There is no browser engine inside, and the window is drawn by the CPU without loading a graphics driver, which keeps memory use low.

## What it does

- **Notes** made of text and tasks, saved while you type. Select, copy, convert and move lines of both kinds together
- **Headings, bold, lists and links** the way Markdown writes them. The signs only show on the line you are in
- **Tasks with an amount**, for shopping lists: click at the right end of a task. It stays empty where you do not need it, and a right click there adds more columns
- **[Tables](#tables)** with check boxes, whose columns fit their text
- **Mind maps and drawings** as parts of a note, as many as you like. A click opens the preview, a double click the editor, a right click everything else. Right-click in the text or use + to insert one. Copied, they are JSON text: paste them into another note, or into an AI, whose answer can be pasted back the same way
- **Contents** of the open note at the bottom of the sidebar, **find** inside a note, and **details** like when it was created
- **Several notes at once:** pull a frame over them with the left mouse button, or Ctrl or Shift and click. Then tag, group, pin or delete them
- **Pin** notes to the top
- **Groups** keep related notes together and out of the main list
- Colored **tags** for notes and groups. Drag a card onto a tag in the sidebar to add it
- **Hide the sidebar** with the arrow at its top. The mouse at the left edge brings it back, or a button: the settings have the choice
- **Search** in titles and tasks, also inside groups. Filter by priority or deadline, sort by edit time, creation time, title, priority or deadline
- **Windows notifications** for reminders and passed deadlines. Click one to open its note
- **File attachments**, by button or drag and drop
- **Trash** with restore and permanent deletion
- **Light and dark**, and [themes](#themes) from JSON files with their own colors, font and background
- Tray icon, optional start with Windows. The window opens where it was, with the same note
- **Workspaces:** other notes in a folder and a window of their own, from the settings

### Tables

Right-click in a note, then **Table**. A click writes into a cell, `Tab` and `Enter` go on to the next one, and after the last there is a new row. `Shift+Enter` makes a new line in the cell, and long text wraps.

- A column is as wide as its text. Pull the line behind it to choose the width yourself, double-click it to undo that
- Right-click for everything else: a check box in a cell or in a whole column, rows and columns, and **Auto resize**, which finds the widths that need the fewest lines
- Cells from a spreadsheet and Markdown tables, which is how AIs write them, can be pasted. A right click on a task makes a table of the whole list

### Knowledge

Write `[[name of a note]]` to link to it, and `![[name of a note]]` to show it inside another one. Both sides know about the link. The page **Knowledge** shows a map of all notes, topics (right-click a word to add one), clusters, and a review: notes without a connection, duplicates, links that lead nowhere and statements without a source.

### Mind maps

Point at a box and four arrows appear. Pull one onto any other box to connect them, drop it on the paper for a new box there, or click it. A box that hangs nowhere yet becomes a branch, any other gets an arrow. Drag on the paper to select several boxes, which then move, get a color, are copied and deleted together. Right-click a box, a line or the paper for the rest. The middle or right mouse button, or Space, moves the paper, and the wheel zooms.

### Projects

A project has a description and its own notes. It takes the checklists of its notes and groups as tasks. From hours, dependencies and working days it plans when each one is done, and shows the critical path, what holds up the most, whether the deadline can be met, and how the plan moved since you kept it. **What if** tries other hours, delays or fewer tasks. **Compare** and **Workload** look at all projects at once.

### Automation

- **Workflows** start when a note is created, changed or tagged, a task is done, a reminder is due, a file arrives in a folder, a webhook is called, at a time, or after another workflow. They check conditions and then change notes, tell you something, run Python or JavaScript, call web addresses or ask an AI. The history shows what each one did. Scripts run with all rights you have
- **Inbox:** save a web page by its address or the comments of a PDF
- **Meetings:** press record before one starts. Your microphone and what the computer plays are recorded, also while the window is closed. After it, or from any audio or video file, the app writes down what was said and, with an AI model, the minutes with decisions and tasks
- **Other programs:** a local API, off at first, that only listens on this computer and needs a token. It creates, reads and changes notes, tasks, amounts, tables, groups and projects. The page lists what it can do
- **AI apps (MCP):** AI apps like Claude can find, write and change notes and tasks. `task-manager.exe --mcp` is the server; the page has buttons that copy what Claude Desktop and Claude Code need. It uses the local API, so the same switch turns it off, and it starts the app in the tray when it is needed. Notes can only be moved to the trash this way, not deleted for good
- Addresses like `taskmanager://note/<id>`, `taskmanager://new` and `taskmanager://search?q=words` open the app

### Assistant

Answers questions about your notes and names the notes the answer comes from. It works with any server that speaks like OpenAI: the Llama app, llama.cpp, LM Studio, Ollama or one on the web. A llama program on this computer is started for a question and ended right after the answer, so it takes no memory in between. If you choose a server on the web, the parts of your notes that belong to a question are sent there.

Speech is written down by [whisper.cpp](https://github.com/ggml-org/whisper.cpp), without a server: the program runs for one file and ends. Put `whisper-cli.exe` and a model like `ggml-base.bin` into a folder `voice` next to the app, or choose them on the Assistant page under **AI model**. A larger model understands more and takes longer.

### Insights

Activity over the year, tasks per week, time per project, and a board of your own. **Files** finds files in folders you choose, by name and by the words in text files. **Data** answers questions in SQL and can change things.

To let any chat bot write notes and projects for you, press **Copy the description for an AI** on that tab. It explains all tables and how they are connected, without anything from your notes. Send it with your wish, paste the whole answer back and press **Run**. If one command fails, nothing is changed. **Undo the last run** takes back up to 20 runs, one after the other, and keeps what you changed yourself since. Settings, workflows and files cannot be changed with SQL.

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
| `Ctrl+N` / `Ctrl+F` | New note / search, or find inside the open note |
| `Esc` | Back to the list |
| `Ctrl+\` | Hide or show the sidebar |
| `Ctrl +` / `Ctrl −` / `Ctrl+0` | Larger, smaller or normal font size, which is also in the settings |
| `Ctrl+L` | Turn the selected lines into tasks, or back into text |
| `Enter` in a task | Next task. On an empty task: back to text |
| `Shift+Enter` in a task | New line |
| `Backspace` at the start of a task | Turn it into text |
| `Alt+↑` / `Alt+↓` | Move the selected lines. The dots in front of a line do the same with the mouse |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |

In a mind map: `Tab` adds a branch, `Enter` a box next to this one, `F2` changes the text, the arrow keys move to the next box, `Ctrl+A`, `Ctrl+C`, `Ctrl+X`, `Ctrl+V`, `Ctrl+D` (duplicate) and `Del` do what they do everywhere, `F` shows everything.

## Code

| Folder | What it is |
| --- | --- |
| `core/` | Data, rules and SQLite storage, with tests. Knows nothing about windows |
| `app/src/` | The program: window, tray, reminders (`shell.rs`), toasts, and `raster.rs`, which draws only the parts of the window that changed |
| `app/src/engine.rs` | Runs workflows. With `api.rs` (local API), `mcp.rs` (AI apps), `watch.rs` (folders), `net.rs` (web, scripts, AI) and `pdf.rs` |
| `app/src/speech.rs` | Records meetings, reads the sound of files and runs whisper |
| `app/src/look/` | Reads theme files and paints the picture behind the window |
| `app/src/ui/` | The interface. `tests.rs` uses it like a person would, without a window |

```bash
cargo test
```

## Your data

Notes are in `%APPDATA%\com.klausjackson.taskmanager`: the database `tasks.db`, folders with attached files, recordings and imported themes. They are not encrypted, and neither is the key of an AI server if you enter one. To make a backup, quit the app and copy the folder. Set the environment variable `TASK_MANAGER_DATA` to use a different folder.
