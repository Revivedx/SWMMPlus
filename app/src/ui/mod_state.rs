//! What the window and its mod list rest on: the queue of messages, and the list's own rows.

use flume::{SendError, Sender};
use swmm_core::mods::Mod;
use swmm_widgets::egui;

use super::Message;

/// Sends a message to the window, from any thread, and has it drawn: it looks at its messages only when it draws, so
/// one sent while it is idle would wait until the mouse moves over it.
#[derive(Clone, Debug)]
pub struct MessageSender {
    queue: Sender<Message>,
    ctx: egui::Context,
}

impl MessageSender {
    pub fn new(queue: Sender<Message>, ctx: egui::Context) -> Self {
        Self { queue, ctx }
    }

    pub fn send(&self, message: Message) -> Result<(), SendError<Message>> {
        self.queue.send(message)?;
        self.ctx.request_repaint();
        Ok(())
    }
}

/// The profile's mods after one was added or updated (`saved`), with what the player changed in the window's list
/// (`rows`) and hasn't applied yet: which mods are on, and their order.
pub fn keep_unapplied(rows: &[Mod], mut saved: Vec<Mod>) -> Vec<Mod> {
    let mut mods = Vec::with_capacity(saved.len());
    for row in rows {
        // (the new version of a mod is another mod to the profile: it takes the row of the one that is gone)
        let new = |m: &Mod| !rows.contains(m);
        let found = saved
            .iter()
            .position(|m| m == row)
            .or_else(|| saved.iter().position(|m| new(m) && m.meta.name == row.meta.name))
            .or_else(|| saved.iter().position(new));
        if let Some(found) = found {
            let mut mod_ = saved.remove(found);
            mod_.enabled = row.enabled;
            mods.push(mod_);
        }
    }
    mods.append(&mut saved);
    mods
}

/// The list as it isn't applied yet: each mod and whether it is on, or nothing when the profile (`saved`) says the same.
pub fn unapplied_rows(rows: &[Mod], saved: &[Mod]) -> Vec<(usize, bool)> {
    let state = |mods: &[Mod]| mods.iter().map(|m| (m.hash(), m.enabled)).collect::<Vec<_>>();
    let rows = state(rows);
    if rows == state(saved) { vec![] } else { rows }
}

/// The profile's mods (`saved`) with the order and the switches of `unapplied_rows` back in place.
pub fn with_unapplied_rows(rows: &[(usize, bool)], mut saved: Vec<Mod>) -> Vec<Mod> {
    let mut mods = Vec::with_capacity(saved.len());
    for (hash, enabled) in rows {
        if let Some(found) = saved.iter().position(|m| m.hash() == *hash) {
            let mut mod_ = saved.remove(found);
            mod_.enabled = *enabled;
            mods.push(mod_);
        }
    }
    mods.append(&mut saved);
    mods
}

/// Moves the selected mods' own rows, in the order they were selected in, to `dest`.
pub fn move_rows(rows: &mut Vec<Mod>, selected: &[Mod], dest: usize) {
    let mut moved = Vec::with_capacity(selected.len());
    for mod_ in selected {
        if let Some(index) = rows.iter().position(|m| m == mod_) {
            moved.push(rows.remove(index));
        }
    }
    for (i, mod_) in moved.into_iter().enumerate() {
        rows.insert((dest + i).min(rows.len()), mod_);
    }
}

/// The selection holds copies of the rows: each one is made again from its row, and one without a row goes.
pub fn refresh_selected(rows: &[Mod], selected: &mut Vec<Mod>) {
    *selected = selected.iter().filter_map(|mod_| rows.iter().find(|m| *m == mod_)).cloned().collect();
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn mod_(name: &str, version: &str, enabled: bool) -> Mod {
        let hash = name.bytes().chain(version.bytes()).fold(7usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize));
        let meta = serde_json::json!({
            "name": name, "version": version, "author": "", "category": "Other", "description": "",
            "platform": "Universal", "url": null, "option_groups": [], "masters": {},
        });
        serde_json::from_value(serde_json::json!({
            "hash": hash.to_string(), "meta": meta, "path": "", "enabled": enabled, "enabled_options": [],
        }))
        .unwrap()
    }

    fn shown(rows: &[Mod]) -> String {
        let row = |m: &Mod| format!("{}{}{}", m.meta.name, m.meta.version, if m.enabled { "+" } else { "-" });
        rows.iter().map(row).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn a_message_wakes_an_idle_window() {
        let ctx = egui::Context::default();
        let (queue, messages) = flume::unbounded();
        let sender = MessageSender::new(queue, ctx.clone());
        for _ in 0..9 {
            let _ = ctx.run(Default::default(), |_| {});
        }
        assert!(!ctx.has_requested_repaint());
        std::thread::spawn(move || sender.send(Message::Noop).unwrap()).join().unwrap();
        assert!(ctx.has_requested_repaint());
        assert_eq!(messages.len(), 1);
    }

    #[test]
    fn installing_a_mod_keeps_the_switches_and_the_order_not_applied_yet() {
        let rows = [mod_("C", "1", true), mod_("A", "1", false), mod_("B", "1", true)];
        let on = |name| mod_(name, "1", true);
        assert_eq!(shown(&keep_unapplied(&rows, vec![on("A"), on("B"), on("C"), on("D")])), "C1+ A1- B1+ D1+");
    }

    #[test]
    fn a_new_version_takes_the_row_and_the_switch_of_the_old_one() {
        let rows = [mod_("A", "1", false), mod_("B", "1", true), mod_("C", "1", false)];
        let by_name = vec![mod_("A", "2", true), mod_("B", "1", true), mod_("C", "1", true), mod_("D", "1", true)];
        assert_eq!(shown(&keep_unapplied(&rows, by_name)), "A2- B1+ C1- D1+");
        let renamed = vec![mod_("A", "1", true), mod_("New", "1", false), mod_("C", "1", true)];
        assert_eq!(shown(&keep_unapplied(&rows, renamed)), "A1- New1+ C1-");
    }

    #[test]
    fn a_list_not_applied_yet_comes_back_from_the_profile() {
        let saved = vec![mod_("A", "1", true), mod_("B", "1", true), mod_("C", "1", true)];
        assert!(unapplied_rows(&saved, &saved).is_empty());
        let rows = unapplied_rows(&[mod_("C", "1", true), mod_("A", "1", false), mod_("B", "1", true)], &saved);
        assert_eq!(shown(&with_unapplied_rows(&rows, saved.clone())), "C1+ A1- B1+");
        // (one was removed and another added from somewhere else meanwhile)
        let changed = vec![mod_("A", "1", true), mod_("C", "1", true), mod_("D", "1", true)];
        assert_eq!(shown(&with_unapplied_rows(&rows, changed)), "C1+ A1- D1+");
        assert_eq!(shown(&with_unapplied_rows(&[], saved)), "A1+ B1+ C1+");
    }

    #[test]
    fn moving_a_mod_keeps_its_switch() {
        let mut rows = vec![mod_("A", "1", false), mod_("B", "1", true), mod_("C", "1", true)];
        // (a selection from before the switch was turned off, and with a mod that is gone)
        let selected = [mod_("A", "1", true), mod_("Gone", "1", true)];
        move_rows(&mut rows, &selected, 1);
        assert_eq!(shown(&rows), "B1+ A1- C1+");
        move_rows(&mut rows, &selected, 99);
        assert_eq!(shown(&rows), "B1+ C1+ A1-");
        let two = [mod_("C", "1", true), mod_("B", "1", true)];
        move_rows(&mut rows, &two, 1);
        assert_eq!(shown(&rows), "A1- C1+ B1+");
    }

    #[test]
    fn the_selection_shows_what_the_rows_show() {
        let mut rows = [mod_("A", "1", false), mod_("B", "1", true)];
        rows[0].button_icons = Some(true);
        let mut selected = vec![mod_("Gone", "1", true), mod_("A", "1", true)];
        refresh_selected(&rows, &mut selected);
        assert_eq!(shown(&selected), "A1-");
        assert_eq!(selected[0].button_icons, Some(true));
    }
}
