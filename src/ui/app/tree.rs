//! One traversal defines rendering, select-all, Shift ranges and deletion order.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use crate::model::{Folder, Request, Workspace};

pub(super) enum Row<'a> {
    Folder(&'a Folder, usize, usize),
    Request(&'a Request, usize),
}

#[derive(Default)]
struct Children<'a> {
    folders: Vec<&'a Folder>,
    requests: Vec<&'a Request>,
}

pub(super) fn rows<'a>(
    workspace: &'a Workspace,
    filter: &str,
    collapsed: &HashSet<Uuid>,
) -> Vec<Row<'a>> {
    let mut tree = HashMap::<Option<Uuid>, Children>::new();
    for folder in &workspace.folders {
        tree.entry(folder.parent_id)
            .or_default()
            .folders
            .push(folder);
    }
    for request in &workspace.requests {
        let parent = workspace.request_folders.get(&request.id).copied();
        tree.entry(parent).or_default().requests.push(request);
    }
    let mut rows = Vec::new();
    let filter = filter.trim().to_lowercase();
    append(
        &mut tree,
        None,
        0,
        &filter,
        (!filter.is_empty()).then_some(collapsed),
        &mut rows,
    );
    rows
}

fn append<'a>(
    tree: &mut HashMap<Option<Uuid>, Children<'a>>,
    parent: Option<Uuid>,
    depth: usize,
    filter: &str,
    filtered_collapsed: Option<&HashSet<Uuid>>,
    rows: &mut Vec<Row<'a>>,
) -> usize {
    let Some(children) = tree.remove(&parent) else {
        return 0;
    };
    let mut count = 0;
    for folder in children.folders {
        let index = rows.len();
        rows.push(Row::Folder(folder, depth, 0));
        let matches = filter.is_empty() || folder.name.to_lowercase().contains(filter);
        let total = append(
            tree,
            Some(folder.id),
            depth + 1,
            if matches { "" } else { filter },
            filtered_collapsed,
            rows,
        );
        count += total;
        if !matches && rows.len() == index + 1 {
            rows.pop();
        } else {
            rows[index] = Row::Folder(folder, depth, total);
            if filtered_collapsed.map_or(folder.collapsed, |ids| ids.contains(&folder.id)) {
                rows.truncate(index + 1);
            }
        }
    }
    for request in children.requests {
        if filter.is_empty()
            || request.name.to_lowercase().contains(filter)
            || request.url.to_lowercase().contains(filter)
        {
            rows.push(Row::Request(request, depth));
            count += 1;
        }
    }
    count
}

pub(super) fn request_ids(rows: &[Row]) -> Vec<Uuid> {
    rows.iter()
        .filter_map(|row| match row {
            Row::Request(r, _) => Some(r.id),
            _ => None,
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Selection {
    pub ids: HashSet<Uuid>,
    anchor: Option<Uuid>,
}

impl Selection {
    pub fn reset(&mut self, active: Option<Uuid>) {
        self.ids.clear();
        self.ids.extend(active);
        self.anchor = active;
    }

    /// Hidden rows leave the selection. Restore the open request when it
    /// reappears unless the user explicitly toggled off the last selection.
    pub fn sync(&mut self, visible: &[Uuid], active: Option<Uuid>) {
        let visible: HashSet<_> = visible.iter().copied().collect();
        self.ids.retain(|id| visible.contains(id));
        if self.anchor.is_some_and(|id| !visible.contains(&id)) {
            self.anchor = None;
        }
        if self.ids.is_empty()
            && self.anchor.is_none()
            && active.is_some_and(|id| visible.contains(&id))
        {
            self.reset(active);
        }
    }

    pub fn click(&mut self, id: Uuid, visible: &[Uuid], toggle: bool, range: bool) {
        self.sync(visible, None);
        if range
            && let Some(start) = visible.iter().position(|v| Some(*v) == self.anchor)
            && let Some(end) = visible.iter().position(|v| *v == id)
        {
            if !toggle {
                self.ids.clear();
            }
            self.ids.extend(&visible[start.min(end)..=start.max(end)]);
        } else if toggle {
            if !self.ids.insert(id) {
                self.ids.remove(&id);
            }
            self.anchor = Some(id);
        } else {
            self.reset(Some(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_follow_visible_order_and_filtering_excludes_hidden_selections() {
        let mut ws = Workspace::sample();
        let [a, b, c] = std::array::from_fn(|i| ws.requests[i].id);
        let folder = ws.add_folder("Examples".into(), None);
        ws.move_requests(&[b, c].into(), Some(folder));
        let visible = request_ids(&rows(&ws, "", &HashSet::new()));
        assert_eq!(visible, [b, c, a]);
        let mut selection = Selection::default();
        selection.click(a, &visible, false, false);
        selection.click(c, &visible, false, true);
        assert_eq!(selection.ids, [a, c].into());
        selection.click(b, &visible, true, false);
        selection.click(c, &visible, true, false);
        assert_eq!(selection.ids, [a, b].into());
        ws.folders[0].collapsed = true;
        let visible = request_ids(&rows(&ws, "", &HashSet::new()));
        assert_eq!(visible, [a]);
        selection.sync(&visible, Some(b));
        assert_eq!(selection.ids, [a].into());
        assert_eq!(request_ids(&rows(&ws, "POST", &HashSet::new())), [b]);
        assert_eq!(request_ids(&rows(&ws, "examples", &HashSet::new())), [b, c]);
        assert!(request_ids(&rows(&ws, "POST", &[folder].into())).is_empty());
        assert!(ws.folders[0].collapsed);
    }
}
