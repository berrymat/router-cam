//! The list of a CarveCo file's tools to choose from, as the rows of a tree: the file's own
//! groups, each with the groups and tools in it one step further in.
//!
//! The panel's table knows only rows with an id. It remembers which ids are selected, also when
//! the rows change, and never forgets one by itself. So an id carries the list it belongs to
//! (and for a group how often it was folded): what was selected in another list, or only clicked
//! on the way to a double-click on a group, then no longer counts.

use crate::camjob::{carveco_list, CarvecoListed};
use crate::tdb::Database;
use serde_json::{json, Value};

/// A list longer than this starts with its groups closed.
const LONG: usize = 30;

/// What the panel shows, kept between the presses on it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    pub file: String,
    pub only: String,
    /// How many tools the file had when it was listed.
    pub tools: usize,
    /// Counts up with every new list.
    pub list: u64,
    /// The numbers of the groups that are open.
    pub open: Vec<usize>,
    /// The groups opened or closed by hand, each with how often.
    pub folded: Vec<(usize, u64)>,
}

impl View {
    pub fn from_json(v: &Value) -> Option<View> {
        let n = |v: &Value| v.as_u64().unwrap_or(0);
        Some(View {
            file: v["file"].as_str()?.to_string(),
            only: v["only"].as_str().unwrap_or("").to_string(),
            tools: n(&v["tools"]) as usize,
            list: n(&v["list"]),
            open: v["open"].as_array().into_iter().flatten().map(|g| n(g) as usize).collect(),
            folded: v["folded"].as_array().into_iter().flatten().map(|g| (n(&g[0]) as usize, n(&g[1]))).collect(),
        })
    }

    pub fn to_json(&self) -> Value {
        json!({"file": self.file, "only": self.only, "tools": self.tools, "list": self.list, "open": self.open, "folded": self.folded})
    }

    fn times(&self, group: usize) -> u64 {
        self.folded.iter().find(|(g, _)| *g == group).map_or(0, |(_, n)| *n)
    }

    fn group_id(&self, group: usize) -> String {
        format!("{}:g{group}:{}", self.list, self.times(group))
    }

    fn tool_id(&self, index: usize) -> String {
        format!("{}:t{index}", self.list)
    }

    /// Opens a closed group, closes an open one. `row` is the id of the row double-clicked;
    /// `false` when that is no group of this list.
    pub fn fold(&mut self, tree: &Tree, row: &str) -> bool {
        let Some(g) = (0..tree.groups.len()).find(|g| self.group_id(*g) == row) else { return false };
        match self.open.iter().position(|o| *o == g) {
            Some(i) => drop(self.open.remove(i)),
            None => self.open.push(g),
        }
        match self.folded.iter_mut().find(|(f, _)| *f == g) {
            Some((_, n)) => *n += 1,
            None => self.folded.push((g, 1)),
        }
        true
    }
}

#[derive(Debug)]
enum Item {
    Group(usize),
    Tool(usize),
}

#[derive(Debug)]
struct Group {
    name: String,
    items: Vec<Item>,
}

#[derive(Debug)]
pub struct Tree {
    pub list: Vec<CarvecoListed>,
    groups: Vec<Group>,
    top: Vec<Item>,
}

/// One line of the panel's table.
#[derive(Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub indent: i64,
    pub name: String,
    pub what: String,
    pub note: String,
}

impl Tree {
    /// The file's tools that match `only`, in the file's order, under the groups they are in.
    /// Groups of one name in the same place are one group.
    pub fn new(library: &Value, db: &Database, only: &str) -> Tree {
        let mut tree = Tree { list: carveco_list(library, db, only), groups: Vec::new(), top: Vec::new() };
        for i in 0..tree.list.len() {
            let mut at: Option<usize> = None;
            for name in &db.tools[tree.list[i].index].groups {
                let items = at.map_or(&tree.top, |g| &tree.groups[g].items);
                let have = items.iter().find_map(|item| match item {
                    Item::Group(g) if tree.groups[*g].name == *name => Some(*g),
                    _ => None,
                });
                at = Some(have.unwrap_or_else(|| {
                    let g = tree.groups.len();
                    tree.groups.push(Group { name: name.clone(), items: Vec::new() });
                    tree.items(at).push(Item::Group(g));
                    g
                }));
            }
            tree.items(at).push(Item::Tool(i));
        }
        tree
    }

    fn items(&mut self, group: Option<usize>) -> &mut Vec<Item> {
        match group {
            Some(g) => &mut self.groups[g].items,
            None => &mut self.top,
        }
    }

    /// How many of the tools listed can come in.
    pub fn can(&self) -> usize {
        self.list.iter().filter(|l| l.note.is_empty()).count()
    }

    /// The groups open to begin with: all of them in a short list; in a long one only those
    /// with every tool in them, which would hide the whole list when closed.
    pub fn first_open(&self) -> Vec<usize> {
        let short = self.list.len() <= LONG;
        (0..self.groups.len()).filter(|g| short || self.within(*g).len() == self.list.len()).collect()
    }

    /// The tools in a group and in the groups in it, as places in `list`.
    fn within(&self, group: usize) -> Vec<usize> {
        let mut all = Vec::new();
        for item in &self.groups[group].items {
            match item {
                Item::Group(g) => all.extend(self.within(*g)),
                Item::Tool(i) => all.push(*i),
            }
        }
        all
    }

    /// The lines to show: a closed group's own line only.
    pub fn rows(&self, view: &View) -> Vec<Row> {
        let mut rows = Vec::new();
        self.lay(&self.top, 0, view, &mut rows);
        rows
    }

    fn lay(&self, items: &[Item], indent: i64, view: &View, rows: &mut Vec<Row>) {
        for item in items {
            match item {
                Item::Group(g) => {
                    let open = view.open.contains(g);
                    let tools = self.within(*g);
                    let can = tools.iter().filter(|i| self.list[**i].note.is_empty()).count();
                    rows.push(Row {
                        id: view.group_id(*g),
                        indent,
                        name: format!("{} {}", if open { "\u{25bc}" } else { "\u{25b6}" }, self.groups[*g].name),
                        what: if tools.len() == 1 { "1 tool".into() } else { format!("{} tools", tools.len()) },
                        note: if can == tools.len() { String::new() } else { format!("{can} can come in") },
                    });
                    if open {
                        self.lay(&self.groups[*g].items, indent + 1, view, rows);
                    }
                }
                Item::Tool(i) => {
                    let l = &self.list[*i];
                    rows.push(Row { id: view.tool_id(l.index), indent, name: l.name.clone(), what: l.what.clone(), note: l.note.clone() });
                }
            }
        }
    }

    /// The tools the selected rows stand for, as places in the file: a group stands for all the
    /// tools listed in it. A tool that cannot come in counts only when its own row is selected.
    /// Rows of another list are passed over.
    pub fn picked(&self, view: &View, rows: &str) -> Vec<usize> {
        let ids: Vec<&str> = rows.split(',').map(str::trim).collect();
        let mut picked: Vec<usize> = self.list.iter().map(|l| l.index).filter(|i| ids.contains(&view.tool_id(*i).as_str())).collect();
        for g in (0..self.groups.len()).filter(|g| ids.contains(&view.group_id(*g).as_str())) {
            picked.extend(self.within(g).iter().map(|i| &self.list[*i]).filter(|l| l.note.is_empty()).map(|l| l.index));
        }
        picked.sort_unstable();
        picked.dedup();
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tdb::{parse, sample};

    /// Maker: Hardwood (a, b), c, Softwood (d, and a bowl bit), then Hardwood again (e); f in no group.
    fn maker() -> Database {
        let mut f = sample::File::new();
        let mill = |f: &mut sample::File, name: &str| {
            f.tool("SlotDrillTool", name, "", [0.25, 0.125, 0.1, 12000.0, 100.0, 75.0], (4, 0), &[]);
        };
        f.group("Maker").group("Hardwood");
        mill(&mut f, "a");
        mill(&mut f, "b");
        f.end();
        mill(&mut f, "c");
        f.group("Softwood");
        mill(&mut f, "d");
        f.tool("RoundoverTool", "roundover", "", [0.5, 0.1, 0.09, 17000.0, 120.0, 60.0], (4, 0), &[]);
        f.end().group("Hardwood");
        mill(&mut f, "e");
        f.end().end();
        mill(&mut f, "f");
        parse(&f.bytes).unwrap()
    }

    fn lines(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| format!("{}{}", "  ".repeat(r.indent as usize), r.name)).collect()
    }

    #[test]
    fn the_tools_are_listed_under_their_groups() {
        let db = maker();
        let tree = Tree::new(&json!([]), &db, "");
        let mut view = View { list: 1, open: tree.first_open(), ..View::default() };
        let rows = tree.rows(&view);
        assert_eq!(lines(&rows), ["▼ Maker", "  ▼ Hardwood", "    a", "    b", "    e", "  c", "  ▼ Softwood", "    d", "    roundover", "f"]);
        assert_eq!((rows[0].what.as_str(), rows[0].note.as_str()), ("6 tools", "5 can come in"));
        assert_eq!((rows[1].what.as_str(), rows[1].note.as_str()), ("3 tools", ""));

        // a group closed, and the same one opened again
        assert!(view.fold(&tree, &rows[1].id));
        let closed = tree.rows(&view);
        assert_eq!(lines(&closed), ["▼ Maker", "  ▶ Hardwood", "  c", "  ▼ Softwood", "    d", "    roundover", "f"]);
        // a double-click on a tool, or on a row as it was before, does nothing
        assert!(!view.fold(&tree, &rows[2].id) && !view.fold(&tree, &rows[1].id));
        assert!(view.fold(&tree, &closed[1].id));
        assert_eq!(lines(&tree.rows(&view)), lines(&rows));

        // words leave out the groups with nothing in them; what is kept between presses comes back
        assert_eq!(lines(&Tree::new(&json!([]), &db, "softwood").rows(&view)).len(), 4);
        view.file = "x.tdb".into();
        assert_eq!(View::from_json(&view.to_json()), Some(view));
    }

    #[test]
    fn a_selected_group_stands_for_its_tools() {
        let db = maker();
        let tree = Tree::new(&json!([]), &db, "");
        let mut view = View { list: 2, open: tree.first_open(), ..View::default() };
        let rows = tree.rows(&view);
        let id = |name: &str| rows.iter().find(|r| r.name.trim_start_matches("▼ ") == name).unwrap().id.clone();
        let names = |view: &View, ids: &[String]| -> String { tree.picked(view, &ids.join(",")).iter().map(|i| db.tools[*i].name.as_str()).collect::<Vec<_>>().join(" ") };
        assert_eq!(names(&view, &[id("b"), id("f")]), "b f");
        assert_eq!(names(&view, &[id("Hardwood")]), "a b e");
        // all in it, the groups in it too, once each, and not the one that cannot come in
        assert_eq!(names(&view, &[id("Maker"), id("a")]), "a b c d e");
        assert_eq!(names(&view, &[id("roundover")]), "roundover");
        // only the tools the words left in the list
        let few = Tree::new(&json!([]), &db, "softwood");
        assert_eq!(few.picked(&view, &few.rows(&View { list: 2, ..View::default() })[0].id).len(), 1);

        // the click that began a double-click on a group does not select it; a tool's stays
        view.fold(&tree, &id("Hardwood"));
        assert_eq!(names(&view, &[id("Hardwood"), id("b")]), "b");
        // nothing selected in an earlier list counts in this one
        view.list = 3;
        assert_eq!(names(&view, &[id("Maker"), id("a")]), "");
    }

    #[test]
    fn a_long_list_starts_closed_but_for_the_group_around_it_all() {
        let mut f = sample::File::new();
        f.group("Maker");
        for g in ["Hardwood", "Softwood"] {
            f.group(g);
            for n in 0..20 {
                f.tool("SlotDrillTool", &format!("{g} {n}"), "", [0.25, 0.125, 0.1, 12000.0, 100.0, 75.0], (4, 0), &[]);
            }
            f.end();
        }
        f.end();
        let tree = Tree::new(&json!([]), &parse(&f.bytes).unwrap(), "");
        let view = View { open: tree.first_open(), ..View::default() };
        assert_eq!(lines(&tree.rows(&view)), ["▼ Maker", "  ▶ Hardwood", "  ▶ Softwood"]);
    }
}
