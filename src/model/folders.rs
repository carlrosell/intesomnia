use std::collections::HashSet;

use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Folder {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub parent_id: Option<Uuid>,
    #[serde(default)]
    pub collapsed: bool,
}

impl Workspace {
    pub fn folder(&self, id: Uuid) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    pub fn add_folder(&mut self, name: String, parent_id: Option<Uuid>) -> Uuid {
        let id = Uuid::new_v4();
        self.folders.push(Folder {
            id,
            name,
            parent_id: None,
            collapsed: false,
        });
        self.move_folder(id, parent_id);
        id
    }

    pub fn can_move_folder(&self, id: Uuid, mut parent: Option<Uuid>) -> bool {
        // Bound the walk even for a hand-edited workspace with a cycle.
        for _ in 0..=self.folders.len() {
            let Some(target) = parent else { return true };
            if target == id {
                return false;
            }
            let Some(folder) = self.folder(target) else {
                return false;
            };
            parent = folder.parent_id;
        }
        false
    }

    pub fn move_folder(&mut self, id: Uuid, parent: Option<Uuid>) {
        if self.can_move_folder(id, parent)
            && let Some(folder) = self.folders.iter_mut().find(|f| f.id == id)
        {
            folder.parent_id = parent;
            self.expand(parent);
        }
    }

    pub fn move_requests(&mut self, ids: &HashSet<Uuid>, parent: Option<Uuid>) {
        if parent.is_some_and(|id| self.folder(id).is_none()) {
            return;
        }
        for request in &self.requests {
            if ids.contains(&request.id) {
                match parent {
                    Some(folder) => {
                        self.request_folders.insert(request.id, folder);
                    }
                    None => {
                        self.request_folders.remove(&request.id);
                    }
                }
            }
        }
        self.expand(parent);
    }

    fn expand(&mut self, parent: Option<Uuid>) {
        if let Some(folder) = self.folders.iter_mut().find(|f| Some(f.id) == parent) {
            folder.collapsed = false;
        }
    }

    /// Removing a folder promotes its children one level, preserving all requests.
    pub fn remove_folder(&mut self, id: Uuid) {
        let Some(folder) = self.folder(id) else {
            return;
        };
        let parent = folder.parent_id;
        self.folders.retain(|f| f.id != id);
        for child in &mut self.folders {
            if child.parent_id == Some(id) {
                child.parent_id = parent;
            }
        }
        self.request_folders.retain(|_, folder| {
            if *folder == id {
                let Some(parent) = parent else { return false };
                *folder = parent;
            }
            true
        });
    }

    pub fn remove_requests(&mut self, ids: &HashSet<Uuid>) {
        self.requests.retain(|r| !ids.contains(&r.id));
        self.request_folders.retain(|id, _| !ids.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_round_trip_and_promote_contents_without_cycles() {
        let mut ws: Workspace = serde_json::from_str(r#"{"requests":[]}"#).unwrap();
        let request = Request::new_http();
        let id = request.id;
        ws.requests.push(request);
        let root = ws.add_folder("API".into(), None);
        let child = ws.add_folder("Users".into(), Some(root));
        let nested = ws.add_folder("Auth".into(), Some(child));
        ws.move_requests(&[id].into(), Some(child));
        ws.move_folder(root, Some(nested));
        assert_eq!(ws.folder(root).unwrap().parent_id, None);
        let mut ws: Workspace = serde_json::from_slice(&serde_json::to_vec(&ws).unwrap()).unwrap();
        ws.remove_folder(child);
        assert_eq!(ws.folder(nested).unwrap().parent_id, Some(root));
        assert_eq!(ws.request_folders[&id], root);
        ws.remove_folder(root);
        assert!(ws.request_folders.is_empty());
        assert_eq!(ws.folder(nested).unwrap().parent_id, None);
        assert!(ws.request(id).is_some());
    }

    #[test]
    fn move_and_delete_groups_without_affecting_siblings() {
        let mut ws = Workspace::sample();
        let ids = [ws.requests[0].id, ws.requests[2].id].into();
        let folder = ws.add_folder("Saved".into(), None);
        ws.folders[0].collapsed = true;
        ws.move_requests(&ids, Some(folder));
        assert!(!ws.folders[0].collapsed);
        assert_eq!(ws.request_folders.len(), 2);
        ws.move_requests(&ids, None);
        assert!(ws.request_folders.is_empty());
        ws.move_requests(&ids, Some(folder));
        let survivor = ws.requests[1].id;
        ws.remove_requests(&ids);
        assert!(ws.request_folders.is_empty());
        assert_eq!(ws.requests.len(), 1);
        assert_eq!(ws.requests[0].id, survivor);
    }
}
