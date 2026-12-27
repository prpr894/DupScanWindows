use crate::{
    media::{Fingerprint, TextPool},
    model::*,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

/// A BK-tree indexes only group representatives. Every accepted file has to match
/// the representative itself, so a chain of near matches cannot bridge two groups.
struct Branch {
    anchors: Vec<usize>,
    edges: Vec<(u32, usize)>,
}
#[derive(Default)]
struct Index {
    roots: HashMap<Kind, usize>,
    branches: Vec<Branch>,
}
pub(crate) type Entry = (FileItem, Fingerprint);

#[derive(Default)]
pub(crate) struct CompareLive {
    pub cursor: usize,
    pub groups: Vec<Group>,
}

impl Index {
    fn insert(&mut self, id: usize, entries: &[Entry]) {
        let (item, fp) = &entries[id];
        let next = self.branches.len();
        let mut cursor = self.roots.get(&item.kind).copied();
        while let Some(i) = cursor {
            let branch = &mut self.branches[i];
            let distance = fp.distance(&entries[branch.anchors[0]].1);
            if distance == 0 {
                branch.anchors.push(id);
                return;
            }
            if let Some((_, child)) = branch.edges.iter().find(|(d, _)| *d == distance) {
                cursor = Some(*child)
            } else {
                branch.edges.push((distance, next));
                break;
            }
        }
        self.roots.entry(item.kind).or_insert(next);
        self.branches.push(Branch {
            anchors: vec![id],
            edges: vec![],
        });
    }
    fn candidates(
        &self,
        id: usize,
        entries: &[Entry],
        threshold: u8,
        control: &Control,
    ) -> Result<Vec<usize>, String> {
        let (item, fp) = &entries[id];
        let mut stack: Vec<_> = self.roots.get(&item.kind).copied().into_iter().collect();
        let mut result = vec![];
        let radius = fp.radius(threshold);
        while let Some(i) = stack.pop() {
            control.check()?;
            let branch = &self.branches[i];
            let d = fp.distance(&entries[branch.anchors[0]].1);
            if d <= radius {
                result.extend_from_slice(&branch.anchors);
            }
            stack.extend(
                branch
                    .edges
                    .iter()
                    .filter(|(dist, _)| dist.abs_diff(d) <= radius)
                    .map(|(_, next)| *next),
            );
        }
        Ok(result)
    }
}

pub(crate) fn compare_from(
    entries: &[Entry],
    threshold: u8,
    control: &Control,
    live: &Mutex<CompareLive>,
) -> Result<(), String> {
    let mut index = Index::default();
    let mut texts = TextPool::default();
    let mut grouped = HashMap::<usize, (usize, u64)>::new();
    // Rebuild the BK-tree and representative map deterministically when resuming.
    let mut matched_ids = HashSet::new();
    let mut anchor_to_group = HashMap::new();
    let start_cursor = {
        let completed = live.lock().unwrap();
        for (idx, g) in completed.groups.iter().enumerate() {
            if let Some(first) = g.files.first() {
                let max_size = g.files.iter().map(|f| f.size).max().unwrap_or(0);
                anchor_to_group.insert(first.id, (idx, max_size));
            }
            for f in g.files.iter().skip(1) {
                matched_ids.insert(f.id);
            }
        }
        completed.cursor
    };
    if start_cursor > 0 {
        for id in 0..start_cursor.min(entries.len()) {
            control.check()?;
            let file_id = entries[id].0.id;
            if !matched_ids.contains(&file_id) {
                index.insert(id, entries);
                if let Some(&info) = anchor_to_group.get(&file_id) {
                    grouped.insert(id, info);
                }
            }
        }
    }
    for (id, (item, fp)) in entries.iter().enumerate().skip(start_cursor) {
        control.check()?;
        let mut best = None;
        let mut best_score = 0.;
        for anchor in index.candidates(id, entries, threshold, control)? {
            control.check()?;
            let (base, other) = &entries[anchor];
            let score = match texts.score((base, other), (item, fp), threshold, control) {
                Ok(score) => score,
                Err(e) => {
                    control.check()?;
                    control.issue(&item.path, e);
                    continue;
                }
            };
            if score + 1e-8 >= f64::from(threshold) && score > best_score {
                best = Some(anchor);
                best_score = score;
                if score >= 100. {
                    break;
                }
            }
        }
        // Commit an entire match at once, never an anchor without its second file.
        control.commit(|p| {
            // A single append-only group list serves both results and checkpoints.
            // Only capture() copies it, when a user actually saves a paused scan.
            let mut state = live.lock().unwrap();
            if let Some(anchor) = best {
                let groups = &mut state.groups;
                let (i, max_size) = grouped.entry(anchor).or_insert_with(|| {
                    let a = entries[anchor].0.clone();
                    let size = a.size;
                    let idx = groups.len();
                    groups.push(Group::new(idx as u32, vec![a], 100.));
                    p.groups += 1;
                    (idx, size)
                });
                let g = &mut groups[*i];
                g.score = g.score.min(best_score);
                let extra = item.size.min(*max_size);
                *max_size = (*max_size).max(item.size);
                g.savings += extra;
                let mut matched = item.clone();
                matched.similarity = best_score;
                g.files.push(matched);
                p.savings += extra;
            } else {
                index.insert(id, entries);
            }
            state.cursor = id + 1;
            p.done += 1;
        })?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn appending_to_large_group_keeps_existing_members_in_place() {
    let entries: Vec<_> = (0..4096)
        .map(|id| {
            (
                FileItem {
                    id,
                    path: format!("sample-{id}.png"),
                    size: 25,
                    modified: 0,
                    kind: Kind::Image,
                    width: 10,
                    height: 10,
                    similarity: 100.,
                    stamp: Stamp::default(),
                    full: None,
                },
                Fingerprint::Image {
                    hash: 42,
                    flat: None,
                    width: 10,
                    height: 10,
                },
            )
        })
        .collect();
    let live = Mutex::new(CompareLive::default());
    let ctl = Control::default();
    compare_from(&entries[..2], 85, &ctl, &live).unwrap();
    // Growing the files Vec may relocate its String headers, but duplicating
    // a group on every match would also replace the original path buffers.
    let first_path = live.lock().unwrap().groups[0].files[0].path.as_ptr();
    for end in [3, 4, 5, 511, 512, 2048, 4096] {
        compare_from(&entries[..end], 85, &ctl, &live).unwrap();
        let state = live.lock().unwrap();
        assert_eq!(state.cursor, end);
        assert_eq!(state.groups.len(), 1);
        let files = &state.groups[0].files;
        assert_eq!(files.len(), end);
        assert_eq!(files[0].path.as_ptr(), first_path);
        assert_eq!(state.groups[0].savings, (end as u64 - 1) * 25);
    }
    let progress = ctl.snapshot();
    assert_eq!((progress.done, progress.groups), (4096, 1));
    assert_eq!(progress.savings, 4095 * 25);
}
