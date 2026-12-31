//! Projects: tasks that need each other, and when everything can be done by one person.
//!
//! Days are counted since 1 January 1970 in local time, so nothing here has to know about time zones.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{fail, BlockKind, Millis, Result, Store};

pub type Day = i64;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: String,
    pub start: Day,
    pub deadline: Option<Day>,
    /// That can be worked on it in a day.
    pub hours: f32,
    pub weekends: bool,
    pub note_ids: Vec<String>,
    pub group_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub project_id: String,
    /// The note whose checklist it comes from.
    pub note_id: Option<String>,
    pub title: String,
    pub hours: f32,
    /// How much it counts for the progress of the project.
    pub weight: f32,
    /// In percent.
    pub progress: u8,
    pub deadline: Option<Day>,
    /// Tasks that must be finished before.
    pub needs: Vec<String>,
    pub done_at: Option<Millis>,
}

impl Default for Task {
    fn default() -> Self {
        Self { id: String::new(), project_id: String::new(), note_id: None, title: String::new(), hours: 2.0, weight: 1.0, progress: 0, deadline: None, needs: Vec::new(), done_at: None }
    }
}

impl Task {
    pub fn is_done(&self) -> bool {
        self.progress >= 100
    }

    fn hours_left(&self) -> f32 {
        self.hours * (100 - self.progress.min(100)) as f32 / 100.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Milestone {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub due: Day,
    pub done_at: Option<Millis>,
}

/// A schedule that was kept: the original plan, or an answer to "what if".
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub id: String,
    pub is_baseline: bool,
    pub name: String,
    pub created_at: Millis,
    pub data: PlanData,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanData {
    pub change: Change,
    pub end: Day,
    pub hours: f32,
    /// First and last day of every task.
    pub days: HashMap<String, (Day, Day)>,
}

/// What is different in a "what if".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    /// Of work in a day, instead of those of the project.
    pub hours: Option<f32>,
    pub weekends: Option<bool>,
    /// How long tasks take, in percent of the estimate.
    pub effort: f32,
    /// Days until work goes on.
    pub delay: Day,
    /// Tasks that are left out.
    pub without: Vec<String>,
}

impl Default for Change {
    fn default() -> Self {
        Self { hours: None, weekends: None, effort: 100.0, delay: 0, without: Vec::new() }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slot {
    pub first: Day,
    pub last: Day,
    /// Any delay of this task delays the whole project.
    pub is_critical: bool,
    /// Working hours it can wait without delaying anything.
    pub slack: f32,
    /// Hours of the tasks that wait for this one, directly or not.
    pub waiting: f32,
    pub is_late: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schedule {
    /// Of every task that is still open.
    pub slots: HashMap<String, Slot>,
    /// Hours of work on each day.
    pub load: BTreeMap<Day, f32>,
    pub end: Day,
    pub hours: f32,
    /// Working hours until the deadline.
    pub free: Option<f32>,
    /// Tasks that need each other in a circle. They are planned last.
    pub circle: Vec<String>,
}

impl Schedule {
    pub fn keep(&self, change: Change) -> PlanData {
        PlanData { change, end: self.end, hours: self.hours, days: self.slots.iter().map(|(id, slot)| (id.clone(), (slot.first, slot.last))).collect() }
    }

    /// Tasks that hold up the most work, the worst first.
    pub fn bottlenecks(&self) -> Vec<(&str, f32)> {
        let mut found: Vec<(&str, f32)> = self.slots.iter().filter(|(_, slot)| slot.waiting > 0.0).map(|(id, slot)| (id.as_str(), slot.waiting)).collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        found
    }
}

pub fn is_weekend(day: Day) -> bool {
    // The first day of all was a Thursday.
    (day + 3).rem_euclid(7) >= 5
}

pub fn progress(tasks: &[Task]) -> f32 {
    let all: f32 = tasks.iter().map(|task| task.weight).sum();
    if all <= 0.0 { 0.0 } else { tasks.iter().map(|task| task.weight * task.progress.min(100) as f32).sum::<f32>() / all }
}

/// Puts every task after those it needs. Returns the ones that need each other in a circle too.
fn in_order(needs: &[Vec<usize>]) -> (Vec<usize>, Vec<usize>) {
    let mut open: Vec<usize> = needs.iter().map(Vec::len).collect();
    let mut order: Vec<usize> = (0..needs.len()).filter(|task| open[*task] == 0).collect();
    let mut at = 0;
    while let Some(done) = order.get(at).copied() {
        at += 1;
        for (task, needed) in needs.iter().enumerate() {
            let count = needed.iter().filter(|other| **other == done).count();
            if count > 0 {
                open[task] -= count;
                if open[task] == 0 {
                    order.push(task);
                }
            }
        }
    }
    let placed: HashSet<usize> = order.iter().copied().collect();
    (order, (0..needs.len()).filter(|task| !placed.contains(task)).collect())
}

/// Plans the open tasks one after another: first what others wait for and what is due soon.
pub fn schedule(project: &Project, tasks: &[Task], today: Day, change: &Change) -> Schedule {
    let hours_a_day = change.hours.unwrap_or(project.hours).clamp(0.25, 24.0);
    let weekends = change.weekends.unwrap_or(project.weekends);
    let works = |day: Day| weekends || !is_weekend(day);
    let open: Vec<&Task> = tasks.iter().filter(|task| !task.is_done() && !change.without.contains(&task.id)).collect();
    let places: HashMap<&str, usize> = open.iter().enumerate().map(|(place, task)| (task.id.as_str(), place)).collect();
    let mut needs: Vec<Vec<usize>> = open.iter().map(|task| task.needs.iter().filter_map(|id| places.get(id.as_str()).copied()).collect()).collect();
    let (mut order, circle) = in_order(&needs);
    circle.iter().for_each(|task| needs[*task].retain(|other| !circle.contains(other)));
    order.extend(&circle);
    let hours: Vec<f32> = open.iter().map(|task| (task.hours_left() * change.effort / 100.0).max(0.0)).collect();

    // The critical path, as if any number of tasks could be done at once.
    let count = open.len();
    let mut early = vec![0.0_f32; count];
    for task in &order {
        early[*task] = needs[*task].iter().map(|other| early[*other] + hours[*other]).fold(0.0, f32::max);
    }
    let whole = (0..count).map(|task| early[task] + hours[task]).fold(0.0, f32::max);
    let mut late = vec![whole; count];
    let mut after: Vec<HashSet<usize>> = vec![HashSet::new(); count];
    for task in order.iter().rev() {
        for other in needs[*task].clone() {
            late[other] = late[other].min(late[*task] - hours[*task]);
            let all: Vec<usize> = after[*task].iter().copied().chain([*task]).collect();
            after[other].extend(all);
        }
    }

    // Working hours from the first day until the end of a day.
    let first = project.start.max(today) + change.delay.max(0);
    let until = |day: Day| (first..=day).filter(|day| works(*day)).count() as f32 * hours_a_day;
    // What is due soon also makes those urgent that it needs.
    let mut due: Vec<f32> = open.iter().map(|task| task.deadline.map_or(f32::MAX, until)).collect();
    for task in order.iter().rev() {
        for other in &needs[*task] {
            due[*other] = due[*other].min(if due[*task] == f32::MAX { f32::MAX } else { due[*task] - hours[*task] });
        }
    }

    let mut result = Schedule { hours: hours.iter().sum(), end: first, circle: circle.iter().map(|task| open[*task].id.clone()).collect(), ..Default::default() };
    result.free = project.deadline.map(until);
    let mut done = vec![false; count];
    let (mut day, mut used) = (first, 0.0_f32);
    for _ in 0..count {
        let next = (0..count)
            .filter(|task| !done[*task] && needs[*task].iter().all(|other| done[*other]))
            .min_by(|a, b| due[*a].total_cmp(&due[*b]).then((late[*a] - early[*a] - hours[*a]).total_cmp(&(late[*b] - early[*b] - hours[*b]))).then(a.cmp(b)));
        let Some(task) = next else { break };
        done[task] = true;
        let mut left = hours[task];
        let mut begin = None;
        loop {
            while !works(day) || used >= hours_a_day - 0.001 {
                (day, used) = (day + 1, 0.0);
            }
            begin.get_or_insert(day);
            let now = left.min(hours_a_day - used);
            *result.load.entry(day).or_default() += now;
            used += now;
            left -= now;
            if left <= 0.001 {
                break;
            }
        }
        let slack = (late[task] - early[task] - hours[task]).max(0.0);
        let slot = Slot {
            first: begin.unwrap_or(day),
            last: day,
            is_critical: slack < 0.01 && (whole > 0.0),
            slack,
            waiting: after[task].iter().map(|other| hours[*other]).sum(),
            is_late: open[task].deadline.or(project.deadline).is_some_and(|deadline| day > deadline),
        };
        result.end = result.end.max(day);
        result.slots.insert(open[task].id.clone(), slot);
    }
    result
}

fn read_task(row: &Row) -> rusqlite::Result<Task> {
    let needs: String = row.get("needs")?;
    Ok(Task {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        note_id: row.get("note_id")?,
        title: row.get("title")?,
        hours: row.get("hours")?,
        weight: row.get("weight")?,
        progress: row.get("progress")?,
        deadline: row.get("deadline")?,
        needs: serde_json::from_str(&needs).unwrap_or_default(),
        done_at: row.get("done_at")?,
    })
}

/// The words of a checklist item, however they are spaced.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Store {
    pub fn projects(&self) -> Result<Vec<Project>> {
        let mut projects: Vec<Project> = self
            .conn
            .prepare("SELECT id, name, start, deadline, hours, weekends, description FROM projects ORDER BY created_at DESC")?
            .query_map([], |row| {
                Ok(Project { id: row.get(0)?, name: row.get(1)?, start: row.get(2)?, deadline: row.get(3)?, hours: row.get(4)?, weekends: row.get(5)?, description: row.get(6)?, ..Default::default() })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut items = self.conn.prepare("SELECT note_id, group_id FROM project_items WHERE project_id = ?1")?;
        for project in &mut projects {
            let mut rows = items.query([&project.id])?;
            while let Some(row) = rows.next()? {
                project.note_ids.extend(row.get::<_, Option<String>>(0)?);
                project.group_ids.extend(row.get::<_, Option<String>>(1)?);
            }
        }
        Ok(projects)
    }

    /// A new one without an id.
    pub fn save_project(&mut self, project: &Project, now: Millis) -> Result<String> {
        let name = project.name.trim();
        if name.is_empty() {
            return fail("The project needs a name");
        }
        let id = if project.id.is_empty() { Uuid::new_v4().to_string() } else { project.id.clone() };
        let change = self.conn.transaction()?;
        change.execute(
            "INSERT INTO projects (id, name, start, deadline, hours, weekends, created_at, description) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (id) DO UPDATE SET name = ?2, start = ?3, deadline = ?4, hours = ?5, weekends = ?6, description = ?8",
            params![id, name, project.start, project.deadline, project.hours.clamp(0.25, 24.0), project.weekends, now, project.description.trim()],
        )?;
        change.execute("DELETE FROM project_items WHERE project_id = ?1", [&id])?;
        for note in &project.note_ids {
            change.execute("INSERT OR IGNORE INTO project_items (project_id, note_id) VALUES (?1, ?2)", [&id, note])?;
        }
        for group in &project.group_ids {
            change.execute("INSERT OR IGNORE INTO project_items (project_id, group_id) VALUES (?1, ?2)", [&id, group])?;
        }
        change.commit()?;
        self.take_tasks(&id, now)?;
        Ok(id)
    }

    /// The notes stay.
    pub fn delete_project(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM projects WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Of one project, or of all.
    pub fn tasks(&self, project: Option<&str>) -> Result<Vec<Task>> {
        let mut query = self.conn.prepare("SELECT * FROM tasks WHERE ?1 IS NULL OR project_id = ?1 ORDER BY position, created_at")?;
        let tasks = query.query_map([project], read_task)?.collect::<rusqlite::Result<_>>()?;
        Ok(tasks)
    }

    pub fn task(&self, id: &str) -> Result<Option<Task>> {
        Ok(self.conn.query_row("SELECT * FROM tasks WHERE id = ?1", [id], read_task).optional()?)
    }

    /// Makes the tasks of a project agree with the checklists of its notes. What was set for a task stays.
    pub fn take_tasks(&self, project: &str, now: Millis) -> Result<()> {
        let notes = self.load_notes(
            "is_deleted = 0 AND (id IN (SELECT note_id FROM project_items WHERE project_id = ?1) OR group_id IN (SELECT group_id FROM project_items WHERE project_id = ?1))",
            [project],
        )?;
        let known = self.tasks(Some(project))?;
        let change = self.conn.unchecked_transaction()?;
        let mut kept: HashSet<&str> = HashSet::new();
        let mut place: i64 = change.query_row("SELECT coalesce(max(position), 0) FROM tasks WHERE project_id = ?1", [project], |row| row.get(0))?;
        for note in &notes {
            let items = note.body.iter().filter(|block| block.kind == BlockKind::Checklist && !block.text.trim().is_empty());
            let mut fresh: Vec<(String, bool)> = Vec::new();
            for item in items {
                let title = one_line(&item.text);
                let same = known.iter().find(|task| task.note_id.as_ref() == Some(&note.id) && task.title == title && !kept.contains(task.id.as_str()));
                match same {
                    Some(task) => {
                        kept.insert(&task.id);
                        if task.is_done() != item.checked {
                            let progress = if item.checked { 100 } else { 0 };
                            change.execute("UPDATE tasks SET progress = ?2, done_at = ?3 WHERE id = ?1", params![task.id, progress, item.checked.then_some(now)])?;
                        }
                    }
                    None => fresh.push((title, item.checked)),
                }
            }
            let gone: Vec<&Task> = known.iter().filter(|task| task.note_id.as_ref() == Some(&note.id) && !kept.contains(task.id.as_str())).collect();
            // One line that is new and one that is missing: it was written differently.
            if let ([(title, checked)], [task]) = (&fresh[..], &gone[..]) {
                kept.insert(&task.id);
                let progress = if *checked { 100 } else if task.is_done() { 0 } else { task.progress };
                change.execute("UPDATE tasks SET title = ?2, progress = ?3, done_at = ?4 WHERE id = ?1", params![task.id, title, progress, checked.then_some(now)])?;
                continue;
            }
            for (title, checked) in fresh {
                place += 1;
                change.execute(
                    "INSERT INTO tasks (id, project_id, note_id, title, progress, done_at, position, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![Uuid::new_v4().to_string(), project, note.id, title, if checked { 100 } else { 0 }, checked.then_some(now), place, now],
                )?;
            }
        }
        for task in known.iter().filter(|task| task.note_id.is_some() && !kept.contains(task.id.as_str())) {
            change.execute("DELETE FROM tasks WHERE id = ?1", [&task.id])?;
        }
        change.commit()?;
        Ok(())
    }

    /// A new one without an id. A task from a note also changes there.
    pub fn save_task(&mut self, task: &Task, now: Millis) -> Result<String> {
        let title = task.title.trim();
        if title.is_empty() {
            return fail("The task needs a name");
        }
        let old = self.task(&task.id)?;
        let id = if task.id.is_empty() { Uuid::new_v4().to_string() } else { task.id.clone() };
        if self.leads_to(&task.needs, &id)? {
            return fail("These tasks would wait for each other");
        }
        let progress = task.progress.min(100);
        let done_at = (progress == 100).then(|| old.as_ref().and_then(|old| old.done_at).unwrap_or(now));
        self.conn.execute(
            "INSERT INTO tasks (id, project_id, note_id, title, hours, weight, progress, deadline, needs, done_at, created_at, position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, (SELECT coalesce(max(position), 0) + 1 FROM tasks WHERE project_id = ?2))
             ON CONFLICT (id) DO UPDATE SET title = ?4, hours = ?5, weight = ?6, progress = ?7, deadline = ?8, needs = ?9, done_at = ?10",
            params![id, task.project_id, task.note_id, title, task.hours.clamp(0.0, 10_000.0), task.weight.clamp(0.0, 1000.0), progress, task.deadline, serde_json::to_string(&task.needs)?, done_at, now],
        )?;
        if let (Some(note_id), Some(old)) = (&task.note_id, &old) {
            let mut note = self.note(note_id)?;
            let is_done = progress == 100;
            let line = note.body.iter_mut().find(|block| block.kind == BlockKind::Checklist && one_line(&block.text) == old.title);
            if let Some(block) = line.filter(|block| block.checked != is_done || old.title != title) {
                block.checked = is_done;
                if old.title != title {
                    block.text = title.to_owned();
                }
                self.update_note("body = ?2, edited_at = ?3", params![note_id, serde_json::to_string(&note.body)?, now])?;
            }
        }
        Ok(id)
    }

    /// Whether `task` is among the ones that `from` need, directly or not.
    pub(crate) fn leads_to(&self, from: &[String], task: &str) -> Result<bool> {
        let mut open: Vec<String> = from.to_vec();
        let mut seen = HashSet::new();
        while let Some(id) = open.pop() {
            if id == task {
                return Ok(true);
            }
            if seen.insert(id.clone()) {
                open.extend(self.task(&id)?.map(|task| task.needs).unwrap_or_default());
            }
        }
        Ok(false)
    }

    /// A task from a note is a line there, which goes as well.
    pub fn delete_task(&mut self, id: &str, now: Millis) -> Result<()> {
        if let Some((task, note_id)) = self.task(id)?.and_then(|task| task.note_id.clone().map(|note| (task, note))) {
            let mut note = self.note(&note_id)?;
            if let Some(index) = note.body.iter().position(|block| block.kind == BlockKind::Checklist && one_line(&block.text) == task.title) {
                note.body.remove(index);
                self.update_note("body = ?2, edited_at = ?3", params![note_id, serde_json::to_string(&note.body)?, now])?;
            }
        }
        self.conn.execute("DELETE FROM tasks WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn milestones(&self, project: &str) -> Result<Vec<Milestone>> {
        let mut query = self.conn.prepare("SELECT id, project_id, name, due, done_at FROM milestones WHERE project_id = ?1 ORDER BY due")?;
        let found = query.query_map([project], |row| Ok(Milestone { id: row.get(0)?, project_id: row.get(1)?, name: row.get(2)?, due: row.get(3)?, done_at: row.get(4)? }))?.collect::<rusqlite::Result<_>>()?;
        Ok(found)
    }

    pub fn save_milestone(&self, item: &Milestone) -> Result<()> {
        if item.name.trim().is_empty() {
            return fail("The milestone needs a name");
        }
        let id = if item.id.is_empty() { Uuid::new_v4().to_string() } else { item.id.clone() };
        self.conn.execute(
            "INSERT INTO milestones (id, project_id, name, due, done_at) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (id) DO UPDATE SET name = ?3, due = ?4, done_at = ?5",
            params![id, item.project_id, item.name.trim(), item.due, item.done_at],
        )?;
        Ok(())
    }

    pub fn delete_milestone(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM milestones WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The newest first.
    pub fn plans(&self, project: &str) -> Result<Vec<Plan>> {
        let mut query = self.conn.prepare("SELECT id, kind, name, created_at, data FROM plans WHERE project_id = ?1 ORDER BY created_at DESC")?;
        let mut rows = query.query([project])?;
        let mut plans = Vec::new();
        while let Some(row) = rows.next()? {
            let data = serde_json::from_str(&row.get::<_, String>(4)?)?;
            plans.push(Plan { id: row.get(0)?, is_baseline: row.get::<_, String>(1)? == "baseline", name: row.get(2)?, created_at: row.get(3)?, data });
        }
        Ok(plans)
    }

    pub fn save_plan(&self, project: &str, is_baseline: bool, name: &str, data: &PlanData, now: Millis) -> Result<()> {
        let kind = if is_baseline { "baseline" } else { "scenario" };
        self.conn.execute(
            "INSERT INTO plans (id, project_id, kind, name, data, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![Uuid::new_v4().to_string(), project, kind, name.trim(), serde_json::to_string(data)?, now],
        )?;
        Ok(())
    }

    pub fn delete_plan(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM plans WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Starts the clock for a task and stops it for any other.
    pub fn start_clock(&self, project: &str, task: Option<&str>, now: Millis) -> Result<()> {
        self.stop_clock(now)?;
        self.conn.execute("INSERT INTO time_log (project_id, task_id, start) VALUES (?1, ?2, ?3)", params![project, task, now])?;
        Ok(())
    }

    pub fn stop_clock(&self, now: Millis) -> Result<()> {
        self.conn.execute("UPDATE time_log SET stop = max(start, ?1) WHERE stop IS NULL", [now])?;
        Ok(())
    }

    /// The project, the task and since when the clock runs.
    pub fn clock(&self) -> Result<Option<(String, Option<String>, Millis)>> {
        Ok(self.conn.query_row("SELECT project_id, task_id, start FROM time_log WHERE stop IS NULL", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).optional()?)
    }

    /// Hours spent on each project and task.
    pub fn time_spent(&self, now: Millis) -> Result<Vec<(String, Option<String>, f32)>> {
        let mut query = self.conn.prepare("SELECT project_id, task_id, sum(coalesce(stop, ?1) - start) / 3600000.0 FROM time_log GROUP BY project_id, task_id")?;
        let found = query.query_map([now], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, hours: f32, needs: &[&str]) -> Task {
        Task { id: id.into(), title: id.into(), hours, needs: needs.iter().map(|id| id.to_string()).collect(), ..Default::default() }
    }

    /// Monday, 5 January 1970.
    const MONDAY: Day = 4;

    fn project() -> Project {
        Project { start: MONDAY, hours: 5.0, deadline: Some(MONDAY + 4), ..Default::default() }
    }

    #[test]
    fn the_longest_chain_is_critical() {
        let tasks = [task("a", 5.0, &[]), task("b", 10.0, &["a"]), task("c", 2.0, &["a"]), task("d", 5.0, &["b", "c"])];
        let plan = schedule(&project(), &tasks, 0, &Change::default());
        let critical = |id: &str| plan.slots[id].is_critical;
        assert_eq!([critical("a"), critical("b"), critical("c"), critical("d")], [true, true, false, true]);
        assert_eq!(plan.slots["c"].slack, 8.0);
        assert_eq!(plan.bottlenecks()[0], ("a", 17.0));
        assert_eq!((plan.hours, plan.free, plan.end), (22.0, Some(25.0), MONDAY + 4));
        assert!(plan.slots["a"].last < plan.slots["b"].first && plan.slots["b"].last <= plan.slots["d"].first);
    }

    #[test]
    fn work_stops_at_the_weekend() {
        assert_eq!([3, 4, 8, 9, 10, 11].map(|day| is_weekend(day - 1)), [true, true, false, false, true, true]);
        let tasks = [task("a", 30.0, &[])];
        let plan = schedule(&project(), &tasks, 0, &Change::default());
        assert_eq!((plan.end, plan.load.contains_key(&(MONDAY + 5))), (MONDAY + 7, false));
        assert!(plan.slots["a"].is_late);
        let better = schedule(&project(), &tasks, 0, &Change { hours: Some(10.0), ..Default::default() });
        assert_eq!((better.end, better.slots["a"].is_late), (MONDAY + 2, false));
        let shorter = schedule(&project(), &tasks, 0, &Change { without: vec!["a".into()], ..Default::default() });
        assert_eq!(shorter.hours, 0.0);
    }

    #[test]
    fn what_is_due_first_comes_first() {
        let mut tasks = vec![task("a", 5.0, &[]), task("b", 5.0, &[]), task("c", 5.0, &["b"])];
        tasks[2].deadline = Some(MONDAY + 1);
        let plan = schedule(&project(), &tasks, 0, &Change::default());
        assert_eq!((plan.slots["b"].first, plan.slots["c"].first, plan.slots["a"].first), (MONDAY, MONDAY + 1, MONDAY + 2));
    }

    #[test]
    fn circles_do_not_hang() {
        let tasks = [task("a", 1.0, &["b"]), task("b", 1.0, &["a"]), task("c", 1.0, &["a"])];
        let plan = schedule(&project(), &tasks, 0, &Change::default());
        assert_eq!((plan.slots.len(), plan.circle.is_empty()), (3, false));
    }

    #[test]
    fn progress_counts_the_weight() {
        let mut tasks = [task("a", 1.0, &[]), task("b", 1.0, &[])];
        tasks[0].progress = 100;
        tasks[0].weight = 3.0;
        assert_eq!((progress(&tasks), progress(&[])), (75.0, 0.0));
    }
}
