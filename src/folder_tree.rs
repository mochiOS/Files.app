//! Lazily enumerated sidebar folders. Only explicitly expanded directories are read.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub(crate) struct FolderRow {
    pub path: PathBuf,
    pub depth: usize,
    pub expanded: bool,
    pub expandable: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum TreeMove {
    Previous,
    Next,
    First,
    Last,
    Parent,
    Child,
}

pub(crate) enum TreeAction {
    Focus(usize),
    Toggle(usize),
}

pub(crate) fn move_focus(rows: &[FolderRow], index: usize, direction: TreeMove) -> Option<TreeAction> {
    use TreeAction::{Focus, Toggle};
    let row = rows.get(index)?;
    match direction {
        TreeMove::Previous => index.checked_sub(1).map(Focus),
        TreeMove::Next => (index + 1 < rows.len()).then_some(Focus(index + 1)),
        TreeMove::First => Some(Focus(0)),
        TreeMove::Last => Some(Focus(rows.len() - 1)),
        TreeMove::Parent if row.expanded && row.expandable => Some(Toggle(index)),
        TreeMove::Parent => rows[..index]
            .iter()
            .rposition(|parent| parent.depth < row.depth)
            .map(Focus),
        TreeMove::Child if !row.expandable => None,
        TreeMove::Child if !row.expanded => Some(Toggle(index)),
        TreeMove::Child => rows
            .get(index + 1)
            .filter(|child| child.depth > row.depth)
            .map(|_| Focus(index + 1)),
    }
}

#[derive(Default)]
pub(crate) struct TreeTypeAhead {
    prefix: String,
    last_input: Option<Instant>,
}

impl TreeTypeAhead {
    pub fn clear(&mut self) {
        self.prefix.clear();
        self.last_input = None;
    }

    pub fn find(
        &mut self,
        rows: &[FolderRow],
        current: usize,
        root_title: &str,
        input: &str,
        now: Instant,
    ) -> Option<usize> {
        const TIMEOUT: Duration = Duration::from_secs(1);
        const MAX_PREFIX_BYTES: usize = 256;
        if rows.get(current).is_none() || input.len() > MAX_PREFIX_BYTES
            || input.chars().all(char::is_whitespace) || input.chars().any(char::is_control)
        {
            return None;
        }
        let input = input.to_lowercase();
        let continuing = self.last_input.is_some_and(|last| now.duration_since(last) < TIMEOUT)
            && self.prefix.len() + input.len() <= MAX_PREFIX_BYTES;
        let start = if continuing {
            current
        } else {
            self.prefix.clear();
            current + 1
        };
        let repeated = continuing && self.prefix == input;
        self.prefix.push_str(&input);
        self.last_input = Some(now);
        let matching = |prefix: &str, start: usize| {
            (start..rows.len()).chain(0..start).find(|&index| {
                let row = &rows[index];
                let name = if row.depth == 0 {
                    std::borrow::Cow::Borrowed(root_title)
                } else {
                    row.path.file_name().unwrap_or_default().to_string_lossy()
                };
                name.to_lowercase().starts_with(prefix)
            })
        };
        let result = matching(&self.prefix, start);
        if result.is_none() && repeated {
            self.prefix = input;
            return matching(&self.prefix, current + 1);
        }
        result
    }
}

pub(crate) struct FolderTree {
    root: PathBuf,
    expanded: BTreeSet<PathBuf>,
    children: BTreeMap<PathBuf, Vec<PathBuf>>,
}
impl FolderTree {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            expanded: BTreeSet::new(),
            children: BTreeMap::new(),
        }
    }
    pub fn toggle(&mut self, path: &Path) -> io::Result<()> {
        if self.expanded.remove(path) {
            return Ok(());
        }
        // Do not follow symlink directories or enumerate an entire filesystem.
        let mut children = fs::read_dir(path)?
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect::<Vec<_>>();
        children.sort_by(|a, b| {
            a.file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .cmp(
                    &b.file_name()
                        .map(|name| name.to_string_lossy().to_lowercase()),
                )
                .then(a.cmp(b))
        });
        self.children.insert(path.to_path_buf(), children);
        self.expanded.insert(path.to_path_buf());
        Ok(())
    }
    pub fn rows(&self) -> Vec<FolderRow> {
        let mut rows = Vec::new();
        self.append(&self.root, 0, &mut rows);
        rows
    }
    fn append(&self, path: &Path, depth: usize, rows: &mut Vec<FolderRow>) {
        let expanded = self.expanded.contains(path);
        rows.push(FolderRow {
            path: path.to_path_buf(),
            depth,
            expanded,
            expandable: self
                .children
                .get(path)
                .is_none_or(|children| !children.is_empty()),
        });
        if expanded && let Some(children) = self.children.get(path) {
            for child in children {
                self.append(child, depth + 1, rows);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typeahead_continues_a_prefix_cycles_and_expires_without_selecting() {
        fn row(label: &str, depth: usize) -> FolderRow {
            FolderRow {
                path: PathBuf::from(label),
                depth,
                expanded: depth == 0,
                expandable: depth == 0,
            }
        }
        let rows = [row("/", 0), row("/Alpha", 1), row("/Archive", 1), row("/研究", 1)];
        let now = Instant::now();
        let mut search = TreeTypeAhead::default();
        assert_eq!(search.find(&rows, 0, "ホーム", "A", now), Some(1));
        assert_eq!(search.find(&rows, 1, "ホーム", "a", now), Some(2));
        assert_eq!(search.find(&rows, 2, "ホーム", "r", now), Some(2));
        let later = now + Duration::from_secs(2);
        assert_eq!(search.find(&rows, 2, "ホーム", "研", later), Some(3));
        assert_eq!(search.find(&rows, 3, "ホーム", "究", later), Some(3));
        assert_eq!(search.find(&rows, 3, "ホーム", "ホーム", later + Duration::from_secs(2)), Some(0));
        assert_eq!(search.find(&rows, 0, "ホーム", " ", later), None);
        assert_eq!(search.find(&rows, 0, "ホーム", "a\n", later), None);
    }

    #[test]
    fn expands_only_folders_and_preserves_nested_expansion_when_collapsed() {
        let root = std::env::temp_dir().join(format!("mochios-folder-tree-{}", std::process::id()));
        fs::create_dir_all(root.join("System/Library")).unwrap();
        fs::create_dir_all(root.join("Applications")).unwrap();
        fs::write(root.join("file.txt"), "text").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("cycle")).unwrap();
        let mut tree = FolderTree::new(root.clone());
        assert_eq!(tree.rows().len(), 1);
        tree.toggle(&root).unwrap();
        assert_eq!(tree.rows().len(), 3);
        assert!(tree.rows()[1].path.ends_with("Applications"));
        tree.toggle(&root.join("System")).unwrap();
        assert_eq!(tree.rows().last().unwrap().depth, 2);
        tree.toggle(&root).unwrap();
        assert_eq!(tree.rows().len(), 1);
        tree.toggle(&root).unwrap();
        assert_eq!(tree.rows().len(), 4);
        assert!(tree.toggle(&root.join("missing")).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
