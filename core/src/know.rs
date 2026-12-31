//! How notes belong together: references, shared topics, similar words.
//!
//! Nothing of this is kept up to date in the background. It is read from the notes when somebody
//! looks at it, which costs a moment then and nothing the rest of the time.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::params;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{fail, BlockKind, Millis, MindMap, Note, Result, Store};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoteName {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Topic {
    pub id: String,
    pub name: String,
    /// One of [`TOPIC_KINDS`].
    pub kind: String,
    /// Other names for the same thing.
    pub aliases: Vec<String>,
}

pub const TOPIC_KINDS: [&str; 5] = ["concept", "person", "organization", "technology", "location"];

/// Where something in a note came from.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Source {
    pub id: String,
    pub note_id: String,
    /// "link", "document" or "note".
    pub kind: String,
    pub target: String,
    pub title: String,
    pub created_at: Millis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    /// `[[title]]` in the text.
    Reference,
    /// The other note is shown inside.
    Embed,
    /// A node of a mind map stands for the other note.
    Map,
    Source,
    /// Connected by hand.
    Manual,
}

/// From one note to another, as positions in [`Knowledge::notes`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub kind: EdgeKind,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cluster {
    pub name: String,
    pub notes: Vec<usize>,
}

/// Something about a note that somebody may want to look at.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub note: usize,
    pub text: String,
}

/// The titles in `[[title]]` and `[[title|shown text]]`, in order.
pub fn references(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("[[") {
        rest = &rest[start + 2..];
        let Some(end) = rest.find("]]") else { break };
        let inside = &rest[..end];
        if inside.contains(['\n', '[']) {
            continue;
        }
        let title = inside.split('|').next().unwrap_or_default().trim();
        if !title.is_empty() {
            found.push(title);
        }
        rest = &rest[end + 2..];
    }
    found
}

/// Web addresses in a text.
pub fn addresses(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || "<>\"()[]".contains(c)) {
        let start = word.find("https://").or_else(|| word.find("http://"));
        if let Some(url) = start.map(|start| word[start..].trim_end_matches(['.', ',', ';', ':', '!', '?'])) {
            if url.len() > 10 && !found.contains(&url) {
                found.push(url);
            }
        }
    }
    found
}

/// Too common to say anything.
const COMMON: &str = " a about after all also an and any are as at be because been but by can could did do does for from get had has have he her his how if in into is it its just like make may me more most my new no not now of on one only or other our out over she should so some such than that the their them then there these they this to too up us use used very was we were what when where which who will with would you your và là của có cho không các một những được trong khi đã với này để thì mà nó tôi cũng như từ lại ra vào nên hay về theo đến sẽ rồi thêm ";

/// Words that mean something, in lower case.
pub fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().nth(1).is_some() && !word.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_lowercase)
        .filter(|word| !COMMON.contains(&format!(" {word} ")))
}

/// Whether `name` is in `text` as whole words. Both in lower case.
fn mentions(text: &str, name: &str) -> bool {
    let is_word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    !name.is_empty()
        && text.match_indices(name).any(|(at, _)| !is_word(text[..at].chars().next_back()) && !is_word(text[at + name.len()..].chars().next()))
}

/// All notes outside the trash and what connects them.
#[derive(Default)]
pub struct Knowledge {
    pub notes: Vec<Note>,
    pub edges: Vec<Edge>,
    pub topics: Vec<Topic>,
    /// Which notes are about each topic.
    pub topic_notes: Vec<Vec<usize>>,
    /// References to notes that do not exist.
    pub missing: Vec<Finding>,
    texts: Vec<String>,
    /// How much each word says about each note. The squares of one note add up to 1.
    weights: Vec<HashMap<u32, f32>>,
    vocabulary: Vec<String>,
    /// Notes of each word, for words in at least two of them.
    places: HashMap<u32, Vec<usize>>,
}

impl Knowledge {
    fn new(notes: Vec<Note>, topics: Vec<Topic>, manual: &[(String, String)], sources: &[Source]) -> Self {
        let mut all = Self { topics, ..Default::default() };
        let by_id: HashMap<&str, usize> = notes.iter().enumerate().map(|(index, note)| (note.id.as_str(), index)).collect();
        let mut by_title: HashMap<String, usize> = HashMap::new();
        for (index, note) in notes.iter().enumerate().filter(|(_, note)| !note.title.trim().is_empty()) {
            by_title.entry(note.title.trim().to_lowercase()).or_insert(index);
        }

        let mut edges = Vec::new();
        for (from, note) in notes.iter().enumerate() {
            let mut add = |to: Option<&usize>, kind| {
                if let Some(to) = to.filter(|to| **to != from) {
                    edges.push(Edge { from, to: *to, kind });
                }
            };
            for block in &note.body {
                match block.kind {
                    BlockKind::Embed => add(by_id.get(block.text.as_str()), EdgeKind::Embed),
                    BlockKind::Mindmap => {
                        let map: MindMap = serde_json::from_str(&block.text).unwrap_or_default();
                        map.nodes.iter().filter_map(|node| node.note.as_deref()).for_each(|id| add(by_id.get(id), EdgeKind::Map));
                    }
                    BlockKind::Drawing => {}
                    _ => {
                        for title in references(&block.plain()) {
                            let found = by_title.get(&title.to_lowercase());
                            if found.is_none() {
                                all.missing.push(Finding { note: from, text: title.into() });
                            }
                            add(found, EdgeKind::Reference);
                        }
                    }
                }
            }
        }
        for (a, b) in manual {
            if let (Some(from), Some(to)) = (by_id.get(a.as_str()), by_id.get(b.as_str())) {
                edges.push(Edge { from: *from, to: *to, kind: EdgeKind::Manual });
            }
        }
        for source in sources.iter().filter(|source| source.kind == "note") {
            if let (Some(from), Some(to)) = (by_id.get(source.note_id.as_str()), by_id.get(source.target.as_str())) {
                edges.push(Edge { from: *from, to: *to, kind: EdgeKind::Source });
            }
        }
        let mut seen = HashSet::new();
        edges.retain(|edge| seen.insert((edge.from, edge.to, edge.kind as u8)));
        all.edges = edges;

        all.texts = notes.iter().map(|note| format!("{}\n{}", note.title, note.plain()).to_lowercase()).collect();
        all.topic_notes = all.topics.iter().map(|topic| {
            let names: Vec<String> = std::iter::once(&topic.name).chain(&topic.aliases).map(|name| name.to_lowercase()).collect();
            (0..notes.len()).filter(|index| names.iter().any(|name| mentions(&all.texts[*index], name))).collect()
        }).collect();
        all.weigh();
        all.notes = notes;
        all
    }

    fn weigh(&mut self) {
        let mut numbers: HashMap<String, u32> = HashMap::new();
        let mut counts: Vec<HashMap<u32, f32>> = Vec::new();
        for text in &self.texts {
            let mut count = HashMap::new();
            for word in words(text) {
                let next = numbers.len() as u32;
                *count.entry(*numbers.entry(word).or_insert(next)).or_insert(0.0) += 1.0;
            }
            counts.push(count);
        }
        for (index, count) in counts.iter().enumerate() {
            count.keys().for_each(|word| self.places.entry(*word).or_default().push(index));
        }
        let total = counts.len() as f32;
        for count in &mut counts {
            for (word, weight) in count.iter_mut() {
                *weight = (1.0 + weight.ln()) * (1.0 + total / self.places[word].len() as f32).ln();
            }
            let length = count.values().map(|weight| weight * weight).sum::<f32>().sqrt().max(f32::MIN_POSITIVE);
            count.values_mut().for_each(|weight| *weight /= length);
        }
        self.weights = counts;
        self.places.retain(|_, notes| notes.len() > 1);
        self.vocabulary = vec![String::new(); numbers.len()];
        numbers.into_iter().for_each(|(word, number)| self.vocabulary[number as usize] = word);
    }

    pub fn position(&self, id: &str) -> Option<usize> {
        self.notes.iter().position(|note| note.id == id)
    }

    /// Notes with similar words and how similar they are, up to 1. The most similar first.
    pub fn similar(&self, note: usize) -> Vec<(usize, f32)> {
        let mut scores: HashMap<usize, f32> = HashMap::new();
        for (word, weight) in &self.weights[note] {
            for other in self.places.get(word).into_iter().flatten().filter(|other| **other != note) {
                *scores.entry(*other).or_default() += weight * self.weights[*other][word];
            }
        }
        let mut found: Vec<_> = scores.into_iter().collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        found
    }

    /// Finds notes by words that need not all be in them, the best first.
    pub fn search(&self, query: &str) -> Vec<(usize, f32)> {
        let numbers: HashMap<&str, u32> = self.vocabulary.iter().enumerate().map(|(number, word)| (word.as_str(), number as u32)).collect();
        let wanted: Vec<u32> = words(query).flat_map(|word| {
            // "invoice" also finds "invoices".
            let exact = numbers.get(word.as_str()).copied();
            let longer = numbers.iter().filter(|(other, _)| word.chars().count() > 3 && other.starts_with(word.as_str())).map(|(_, number)| *number);
            exact.into_iter().chain(longer).collect::<HashSet<_>>()
        }).collect();
        let mut found: Vec<(usize, f32)> = self.weights.iter().enumerate()
            .map(|(note, weights)| (note, wanted.iter().filter_map(|word| weights.get(word)).sum::<f32>()))
            .filter(|(_, score)| *score > 0.0)
            .collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        found
    }

    /// Notes that nothing leads to and that lead nowhere.
    pub fn orphans(&self) -> Vec<usize> {
        let connected: HashSet<usize> = self.edges.iter().flat_map(|edge| [edge.from, edge.to]).collect();
        (0..self.notes.len()).filter(|index| !connected.contains(index)).collect()
    }

    /// Pairs with the same or nearly the same content.
    pub fn duplicates(&self) -> Vec<(usize, usize, f32)> {
        let mut found = Vec::new();
        for a in 0..self.notes.len() {
            // Two words in common say little if there are only two.
            if self.weights[a].len() < 4 {
                continue;
            }
            for (b, score) in self.similar(a) {
                if score < 0.8 {
                    break;
                }
                if a < b && self.weights[b].len() >= 4 {
                    found.push((a, b, score.min(1.0)));
                }
            }
        }
        found.sort_by(|a, b| b.2.total_cmp(&a.2));
        found
    }

    /// Groups of notes that belong together by their references and their words.
    pub fn clusters(&self) -> Vec<Cluster> {
        let count = self.notes.len();
        let mut near: Vec<BTreeMap<usize, f32>> = vec![BTreeMap::new(); count];
        for edge in &self.edges {
            *near[edge.from].entry(edge.to).or_default() += 0.6;
            *near[edge.to].entry(edge.from).or_default() += 0.6;
        }
        for note in 0..count {
            for (other, score) in self.similar(note).into_iter().take(8).take_while(|(_, score)| *score > 0.12) {
                *near[note].entry(other).or_default() += score;
                *near[other].entry(note).or_default() += score;
            }
        }
        // Everybody joins the group that most of the neighbors are in, until nobody moves.
        let mut group: Vec<usize> = (0..count).collect();
        for _ in 0..30 {
            let mut has_moved = false;
            for note in 0..count {
                let mut votes: BTreeMap<usize, f32> = BTreeMap::new();
                near[note].iter().for_each(|(other, weight)| *votes.entry(group[*other]).or_default() += weight);
                let best = votes.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
                if let Some((best, _)) = best.filter(|(best, _)| *best != group[note]) {
                    group[note] = best;
                    has_moved = true;
                }
            }
            if !has_moved {
                break;
            }
        }
        let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        group.iter().enumerate().for_each(|(note, group)| members.entry(*group).or_default().push(note));
        let mut clusters: Vec<Cluster> = members.into_values().filter(|notes| notes.len() > 1).map(|notes| Cluster { name: self.name_of(&notes), notes }).collect();
        clusters.sort_by_key(|cluster| std::cmp::Reverse(cluster.notes.len()));
        clusters
    }

    /// The words that say most about these notes.
    fn name_of(&self, notes: &[usize]) -> String {
        let mut sums: HashMap<u32, (f32, usize)> = HashMap::new();
        for note in notes {
            for (word, weight) in &self.weights[*note] {
                let sum = sums.entry(*word).or_default();
                *sum = (sum.0 + weight, sum.1 + 1);
            }
        }
        let mut best: Vec<_> = sums.into_iter().filter(|(_, (_, count))| *count > 1).map(|(word, (sum, _))| (word, sum)).collect();
        best.sort_by(|a, b| b.1.total_cmp(&a.1).then(self.vocabulary[a.0 as usize].cmp(&self.vocabulary[b.0 as usize])));
        let names: Vec<&str> = best.iter().take(3).map(|(word, _)| self.vocabulary[*word as usize].as_str()).collect();
        if names.is_empty() { self.notes[notes[0]].label() } else { names.join(", ") }
    }

    /// Names in the notes that are not a topic yet, with a guess what they are and how many notes have them.
    pub fn topic_ideas(&self) -> Vec<(String, &'static str, usize)> {
        let known: HashSet<String> = self.topics.iter().flat_map(|topic| std::iter::once(&topic.name).chain(&topic.aliases)).map(|name| name.to_lowercase()).collect();
        let mut found: HashMap<String, HashSet<usize>> = HashMap::new();
        let mut often: HashMap<String, usize> = HashMap::new();
        for (index, note) in self.notes.iter().enumerate() {
            for name in names_in(&note.plain()) {
                *often.entry(name.clone()).or_default() += 1;
                found.entry(name).or_default().insert(index);
            }
        }
        let mut ideas: Vec<_> = found
            .into_iter()
            .filter(|(name, _)| !known.contains(&name.to_lowercase()) && (often[name] > 1 || name.contains(' ') || guess_kind(name) == "technology"))
            .map(|(name, notes)| { let kind = guess_kind(&name); (name, kind, notes.len()) })
            .collect();
        ideas.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
        ideas.truncate(60);
        ideas
    }

    /// Pairs of topics that look like two names for one thing.
    pub fn same_topics(&self) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        for (a, first) in self.topics.iter().enumerate() {
            for (b, second) in self.topics.iter().enumerate().skip(a + 1) {
                if first.kind == second.kind && may_be_same(&first.name, &second.name) {
                    found.push((a, b));
                }
            }
        }
        found
    }

    /// What is unfinished, disconnected or without a source.
    pub fn audit(&self, sources: &[Source], now: Millis) -> Vec<(&'static str, Vec<Finding>)> {
        const HALF_YEAR: Millis = 182 * 86_400_000;
        let with_source: HashSet<&str> = sources.iter().map(|source| source.note_id.as_str()).collect();
        let find = |text: &dyn Fn(usize, &Note) -> Option<String>| -> Vec<Finding> {
            self.notes.iter().enumerate().filter_map(|(note, item)| text(note, item).map(|text| Finding { note, text })).collect()
        };
        let orphans: HashSet<usize> = self.orphans().into_iter().collect();
        let open = |note: &Note| note.body.iter().filter(|block| block.kind == BlockKind::Checklist && !block.checked).count();
        [
            ("Links to notes that do not exist", self.missing.iter().map(|item| Finding { note: item.note, text: format!("[[{}]]", item.text) }).collect()),
            ("Quotes or figures without a source", find(&|index, note| {
                let text = &self.texts[index];
                let needs = text.lines().any(|line| line.trim_start().starts_with("> ")) || text.contains("according to") || text.contains("theo nghiên cứu") || text.contains('%');
                (needs && !with_source.contains(note.id.as_str()) && addresses(text).is_empty()).then(|| "No source given".into())
            })),
            ("Without a title", find(&|_, note| note.title.trim().is_empty().then(|| note.label()))),
            ("Empty", find(&|_, note| (note.body.iter().all(|block| block.is_written() && block.text.trim().is_empty()) && note.attachments.is_empty()).then(|| "Only a title".into()))),
            ("Open tasks not touched for half a year", find(&|_, note| (open(note) > 0 && now - note.edited_at > HALF_YEAR).then(|| format!("{} open", open(note))))),
            ("Not connected to anything", find(&|index, note| (orphans.contains(&index) && note.tag_ids.is_empty() && note.group_id.is_none()).then(|| "No links, tags or group".into()))),
        ].into_iter().filter(|(_, items): &(_, Vec<Finding>)| !items.is_empty()).collect()
    }
}

/// Runs of words that start with a capital letter, except at the start of a sentence.
fn names_in(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in text.lines() {
        let mut run: Vec<&str> = Vec::new();
        let mut starts_sentence = true;
        let mut run_starts = false;
        let mut finish = |run: &mut Vec<&str>, at_start: bool| {
            let is_strong = |word: &str| word.chars().skip(1).any(char::is_uppercase) || TECHNOLOGY.contains(&format!(" {} ", word.to_lowercase()));
            // The first word of a sentence always has a capital letter, so alone it says nothing.
            if (1..=4).contains(&run.len()) && (!at_start || run.len() > 1 || is_strong(run[0])) && run.iter().any(|word| word.chars().count() > 1) {
                // "Ask Minh" is about Minh.
                let skip = (at_start && run.len() > 1 && STARTERS.contains(&format!(" {} ", run[0].to_lowercase()))) as usize;
                let name = run[skip..].join(" ");
                if words(&name).next().is_some() {
                    names.push(name);
                }
            }
            run.clear();
        };
        for token in line.split_whitespace() {
            let word = token.trim_matches(|c: char| !c.is_alphanumeric());
            let has_capital = word.chars().next().is_some_and(char::is_uppercase) && !token.contains("://");
            if has_capital {
                if run.is_empty() {
                    run_starts = starts_sentence;
                }
                run.push(word);
            } else {
                finish(&mut run, run_starts);
            }
            starts_sentence = token.ends_with(['.', '!', '?', ':']) || word.is_empty();
            if token.ends_with(|c: char| !c.is_alphanumeric()) {
                finish(&mut run, run_starts);
            }
        }
        finish(&mut run, run_starts);
    }
    names
}

/// Words that sentences often start with, and that are no names.
const STARTERS: &str = " a an the this that these those also and but or so if when while after before for from in on at to with by as see ask call meet tell email buy get go visit check read write use add fix make our my your his her their its is are was were can could should will would do does did not no all some every both how what who why where then now today tomorrow yesterday hỏi gọi gặp xem mua đi và nhưng nếu khi sau trước cho từ trong ở với các những một này hôm ngày ";

const TECHNOLOGY: &str = " rust python java javascript typescript kotlin swift go sql sqlite postgresql mysql redis docker kubernetes linux windows android ios git github react vue svelte tauri flutter node html css http api json xml pdf ai llm gpu cpu usb opengl vulkan webgl arduino esp32 blender figma excel ";

fn guess_kind(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    let has = |all: &str| lower.split(' ').any(|word| all.contains(&format!(" {word} ")));
    if has(TECHNOLOGY) {
        "technology"
    } else if has(" inc ltd llc corp corporation company group bank university institute school hospital association foundation công ty trường ngân ") {
        "organization"
    } else if has(" city street river lake mountain island beach airport station province district hà nội sài gòn đà lạt nẵng huế việt nam ") {
        "location"
    } else if has(" mr mrs ms dr prof anh chị ") || (name.split(' ').count() >= 2 && has(" nguyễn trần lê phạm hoàng huỳnh phan vũ võ đặng bùi đỗ hồ ngô dương lý john james mary david michael anna ")) {
        "person"
    } else {
        "concept"
    }
}

pub fn may_be_same(a: &str, b: &str) -> bool {
    let plain = |name: &str| name.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let (x, y) = (plain(a), plain(b));
    if x == y {
        return true;
    }
    let initials = |name: &str| name.split_whitespace().filter_map(|word| word.chars().next()).flat_map(char::to_lowercase).collect::<String>();
    let is_short_for = |short: &str, long: &str| short.chars().count() > 1 && long.contains(' ') && plain(short) == initials(long);
    // "Minh" and "Nguyễn Văn Minh"
    let is_part = |short: &str, long: &str| {
        let long: Vec<String> = long.split_whitespace().map(str::to_lowercase).collect();
        let short: Vec<String> = short.split_whitespace().map(str::to_lowercase).collect();
        long.len() > short.len() && short.iter().all(|word| word.chars().count() > 2 && long.contains(word))
    };
    if is_short_for(a, b) || is_short_for(b, a) || is_part(a, b) || is_part(b, a) {
        return true;
    }
    let longest = x.chars().count().max(y.chars().count());
    longest >= 6 && distance(&x, &y) * 6 <= longest
}

/// How many letters have to change to get from one word to the other.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut above_left = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = above_left + usize::from(x != *y);
            above_left = row[j + 1];
            row[j + 1] = cost.min(above_left + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

impl Store {
    /// Of all notes outside the trash, by title.
    pub fn names(&self) -> Result<Vec<NoteName>> {
        let mut statement = self.conn.prepare("SELECT id, title FROM notes WHERE is_deleted = 0 ORDER BY edited_at DESC")?;
        let rows = statement.query_map([], |row| Ok(NoteName { id: row.get(0)?, title: row.get(1)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn note_by_title(&self, title: &str) -> Result<Option<String>> {
        let wanted = title.trim().to_lowercase();
        Ok(self.names()?.into_iter().find(|note| note.title.trim().to_lowercase() == wanted).map(|note| note.id))
    }

    pub fn knowledge(&self) -> Result<Knowledge> {
        let mut statement = self.conn.prepare("SELECT a, b FROM links")?;
        let manual = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Knowledge::new(self.search(&Default::default())?, self.topics()?, &manual, &self.sources(None)?))
    }

    pub fn set_link(&self, a: &str, b: &str, on: bool) -> Result<()> {
        // One line for both directions.
        self.conn.execute("DELETE FROM links WHERE (a = ?1 AND b = ?2) OR (a = ?2 AND b = ?1)", [a, b])?;
        if on && a != b {
            self.conn.execute("INSERT INTO links (a, b) VALUES (?1, ?2)", [a, b])?;
        }
        Ok(())
    }

    /// References follow a note that got another title. Returns how many notes changed.
    pub fn rename_references(&mut self, old: &str, new: &str, now: Millis) -> Result<usize> {
        let (old, new) = (old.trim(), new.trim());
        let breaks = |title: &str| title.is_empty() || title.contains(['[', ']', '|']);
        // Another note with the old title is what they mean now.
        if old == new || breaks(old) || breaks(new) || self.note_by_title(old)?.is_some() {
            return Ok(0);
        }
        let mut changed = 0;
        for mut note in self.search(&Default::default())? {
            let mut has_changed = false;
            for block in note.body.iter_mut().filter(|block| block.is_written()) {
                let found: Vec<String> = references(&block.text).into_iter().filter(|title| title.to_lowercase() == old.to_lowercase()).map(str::to_owned).collect();
                for title in found {
                    for end in ["]]", "|"] {
                        block.text = block.text.replace(&format!("[[{title}{end}"), &format!("[[{new}{end}"));
                    }
                    has_changed = true;
                }
            }
            if has_changed {
                self.conn.execute("UPDATE notes SET body = ?2, edited_at = ?3 WHERE id = ?1", params![note.id, serde_json::to_string(&note.body)?, now])?;
                changed += 1;
            }
        }
        Ok(changed)
    }

    // --------------------------------------------------------------- topics

    pub fn topics(&self) -> Result<Vec<Topic>> {
        let mut statement = self.conn.prepare("SELECT id, name, kind, aliases FROM topics")?;
        let rows = statement.query_map([], |row| {
            let aliases: String = row.get(3)?;
            Ok(Topic { id: row.get(0)?, name: row.get(1)?, kind: row.get(2)?, aliases: serde_json::from_str(&aliases).unwrap_or_default() })
        })?;
        let mut topics = rows.collect::<rusqlite::Result<Vec<Topic>>>()?;
        topics.sort_by_key(|topic| topic.name.to_lowercase());
        Ok(topics)
    }

    /// Creates a topic if `id` is empty. Returns its id.
    pub fn save_topic(&self, id: &str, name: &str, kind: &str, aliases: &[String]) -> Result<String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 100 {
            return fail("The name of a topic needs 1 to 100 characters.");
        }
        let lower = name.to_lowercase();
        let is_same = |topic: &Topic| topic.name.to_lowercase() == lower || topic.aliases.iter().any(|alias| alias.to_lowercase() == lower);
        if self.topics()?.iter().any(|topic| topic.id != id && is_same(topic)) {
            return fail(format!("\"{name}\" is already a topic."));
        }
        let kind = TOPIC_KINDS.into_iter().find(|known| *known == kind).unwrap_or("concept");
        let id = if id.is_empty() { Uuid::new_v4().to_string() } else { id.into() };
        self.conn.execute(
            "INSERT INTO topics (id, name, kind, aliases) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, kind = excluded.kind, aliases = excluded.aliases",
            params![id, name, kind, serde_json::to_string(aliases)?],
        )?;
        Ok(id)
    }

    pub fn delete_topic(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM topics WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Both are the same thing: the names of `other` become further names of `id`.
    pub fn merge_topics(&self, id: &str, other: &str) -> Result<()> {
        let topics = self.topics()?;
        let find = |id: &str| topics.iter().find(|topic| topic.id == id).cloned();
        let (Some(kept), Some(gone)) = (find(id), find(other)) else { return fail("This topic no longer exists.") };
        let mut aliases = kept.aliases;
        aliases.extend(std::iter::once(gone.name).chain(gone.aliases));
        self.delete_topic(other)?;
        self.save_topic(id, &kept.name, &kept.kind, &aliases).map(drop)
    }

    // -------------------------------------------------------------- sources

    pub fn sources(&self, note: Option<&str>) -> Result<Vec<Source>> {
        let mut statement = self.conn.prepare("SELECT id, note_id, kind, target, title, created_at FROM sources WHERE ?1 IS NULL OR note_id = ?1 ORDER BY created_at")?;
        let rows = statement.query_map([note], |row| {
            Ok(Source { id: row.get(0)?, note_id: row.get(1)?, kind: row.get(2)?, target: row.get(3)?, title: row.get(4)?, created_at: row.get(5)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_source(&self, note: &str, kind: &str, target: &str, title: &str, now: Millis) -> Result<()> {
        let target = target.trim();
        if target.is_empty() {
            return fail("A source needs an address, a file or a note.");
        }
        self.conn.execute("DELETE FROM sources WHERE note_id = ?1 AND target = ?2", [note, target])?;
        let title = if title.trim().is_empty() { target } else { title.trim() };
        self.conn.execute(
            "INSERT INTO sources (id, note_id, kind, target, title, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![Uuid::new_v4().to_string(), note, kind, target, title, now],
        )?;
        Ok(())
    }

    pub fn delete_source(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM sources WHERE id = ?1", [id])?;
        Ok(())
    }
}
