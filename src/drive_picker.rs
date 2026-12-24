//! The "which drive?" panel shared by the speed test and the fake-drive test: every disk with a
//! block bar of its partitions, the partitions listed under it, what each one allows, and a box
//! saying exactly what the test will do (and that nothing is erased).

use crate::bench_ui::{dir_label_locked, mount_dir};
use crate::disks::Disk;
use crate::i18n::t;
use crate::parts::Partition;
use crate::App;
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq)]
pub enum PickMode {
    Speed,
    FakeQuick,
    FakeFull,
}

#[derive(Clone, Copy, PartialEq)]
enum Access {
    /// Files can be written.
    Ready,
    /// Mounted, but the person cannot write there.
    Locked,
    /// Not mounted yet.
    Unmounted,
    /// Nothing to test (no file system).
    None,
}

/// Disks that hold the running system or the person's home folder.
pub(crate) fn is_system_disk(d: &Disk) -> bool {
    const SYSTEM: [&str; 8] = ["/boot", "/usr", "/etc", "/sysroot", "/home", "/var/home", "/var/lib", "/opt"];
    let win = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    // macOS: the startup disk carries the boot-support and recovery containers, and is disk0;
    // treated as the system's even when its mount points could not be read.
    if cfg!(target_os = "macos")
        && (d.dev == "disk0" || d.partitions.iter().any(|p| p.kind.contains("Apple_APFS_ISC") || p.kind.contains("Apple_APFS_Recovery") || p.fs.contains("Apple_APFS_ISC")))
    {
        return true;
    }
    // Partition mount points and the disk's own list (Windows gives "C:\" in one and "C:" in the other).
    d.partitions.iter().flat_map(|p| p.mounts.iter()).chain(d.mounts.iter()).any(|m| {
        m == "/"
            || m == "/var"
            || m.trim_end_matches('\\').eq_ignore_ascii_case(win.trim_end_matches('\\'))
            || SYSTEM.iter().any(|s| m == s || m.starts_with(&format!("{s}/")))
    })
}

fn removable(d: &Disk) -> bool {
    d.details.iter().any(|(k, v)| *k == "d_removable" && v == "yes")
}

/// The entry of `dirs` that belongs to a partition: its mount (or the person's folder inside
/// it), or its device when it is not mounted.
fn entry_of(p: &Partition, dirs: &[(PathBuf, String)]) -> Option<usize> {
    if p.mounts.is_empty() {
        let dev = PathBuf::from(format!("/dev/{}", p.name));
        return dirs.iter().position(|d| d.0 == dev);
    }
    for m in &p.mounts {
        let md = mount_dir(m);
        if let Some(i) = dirs.iter().position(|d| d.0 == md) {
            return Some(i);
        }
    }
    for m in &p.mounts {
        let md = mount_dir(m);
        if let Some(i) = dirs.iter().position(|d| d.0.starts_with(&md) && d.0 != md && !d.1.ends_with(" [u]")) {
            return Some(i);
        }
    }
    None
}

fn access_of(entry: Option<usize>, dirs: &[(PathBuf, String)]) -> Access {
    match entry {
        None => Access::None,
        Some(i) if dirs[i].1.ends_with(" [u]") => Access::Unmounted,
        Some(i) if dir_label_locked(&dirs[i].1) => Access::Locked,
        Some(_) => Access::Ready,
    }
}

/// A choosable line whose text wraps to the width it has (a plain selectable label would grow
/// past the column instead). Returns true when it was clicked.
fn pick_row(ui: &mut egui::Ui, selected: bool, enabled: bool, text: RichText, pal: &crate::theme::Palette) -> bool {
    let fill = if selected { pal.accent.gamma_multiply(0.35) } else { Color32::TRANSPARENT };
    let inner = egui::Frame::new().fill(fill).corner_radius(4).inner_margin(egui::Margin::symmetric(4, 2)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add_enabled(enabled, egui::Label::new(text).wrap().selectable(false));
    });
    let rect = inner.response.rect;
    let resp = ui.interact(rect, inner.response.id.with("pick_row"), if enabled { Sense::click() } else { Sense::hover() });
    if enabled && resp.hovered() && !selected {
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0_f32, pal.accent), egui::StrokeKind::Inside);
    }
    enabled && resp.clicked()
}

impl App {
    fn fs_color(&self, fs: &str) -> Color32 {
        let f = fs.to_lowercase();
        let pal = self.pal();
        if f.contains("ntfs") || f.contains("exfat") || f.contains("fat") {
            pal.accent
        } else if f.contains("btrfs") || f.contains("ext") || f.contains("xfs") || f.contains("apfs") {
            pal.good
        } else {
            pal.unknown
        }
    }

    /// Draws the panel. Returns true when the refresh button was pressed.
    pub(crate) fn drive_picker(&self, ui: &mut egui::Ui, dirs: &[(PathBuf, String)], idx: &mut usize, mode: PickMode, reserve: f32) -> (bool, Option<PathBuf>) {
        let lang = self.settings.language;
        let pal = self.pal();
        let mut refresh = false;
        let mut mounted: Option<PathBuf> = None;
        // For the fake-drive test only drives that can be tested are shown, unless asked for all.
        let all_id = egui::Id::new("pick_show_all");
        let mut all = mode == PickMode::Speed || ui.ctx().data(|d| d.get_temp::<bool>(all_id)).unwrap_or(false);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(t(lang, "pick_title")).strong());
            if ui.button("⟳").on_hover_text(t(lang, "bench_refresh")).clicked() {
                refresh = true;
            }
            if mode != PickMode::Speed && ui.checkbox(&mut all, t(lang, "pick_show_all")).changed() {
                ui.ctx().data_mut(|d| d.insert_temp(all_id, all));
            }
        });
        // Partitions without a usable file system only when asked to show everything.
        let show_none = mode != PickMode::Speed && all;
        // Removable drives first, then other drives, the system's own last.
        let mut disks: Vec<&Disk> = self.pick_disks().iter().collect();
        disks.sort_by_key(|d| (is_system_disk(d), !removable(d)));
        let mut shown_any = false;
        let mut visible: Vec<usize> = Vec::new();
        let mut matched = vec![false; dirs.len()];
        let _ = reserve;
        // No scroll area of its own: the window scrolls as a whole, so no row is cut half-way.
        ui.vertical(|ui| {
            for d in disks {
                if d.partitions.is_empty() {
                    continue;
                }
                let system = is_system_disk(d);
                if system && !all {
                    // Its folders still count as taken, so they do not show up as "other folders".
                    for p in &d.partitions {
                        if let Some(i) = entry_of(p, dirs) {
                            matched[i] = true;
                        }
                    }
                    continue;
                }
                // Partitions this system cannot use (no file system it can read, like ext4 or btrfs
                // on Windows) are left out; a disk with none left is not listed at all.
                let usable = d.partitions.iter().any(|p| show_none || access_of(entry_of(p, dirs), dirs) != Access::None);
                let whole_ok = mode == PickMode::FakeQuick
                    && dirs.iter().any(|e| e.0 == crate::bench_ui::whole_path(d) && self.raw_target(&e.0).is_some());
                if !usable && !whole_ok {
                    continue;
                }
                shown_any = true;
                egui::Frame::new().stroke(Stroke::new(1.0_f32, pal.stroke)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // Header: model, device, size and what kind of disk it is (wraps when narrow).
                    ui.horizontal_wrapped(|ui| {
                        let whole = dirs.iter().position(|e| e.0 == crate::bench_ui::whole_path(d));
                        match whole.filter(|w| mode == PickMode::FakeQuick && self.raw_target(&dirs[*w].0).is_some()) {
                            Some(w) => {
                                // The whole drive can be chosen for the quick test.
                                visible.push(w);
                                let text = RichText::new(format!("{} - {}", d.model, t(lang, "pick_whole"))).strong();
                                if ui.selectable_label(*idx == w, text).clicked() {
                                    *idx = w;
                                }
                            }
                            None => {
                                ui.label(RichText::new(&d.model).strong());
                            }
                        }
                        ui.label(RichText::new(format!("/dev/{} · {}", d.dev, self.bytes_text(d.size_bytes))).color(pal.muted));
                        let (tag, color) = if system {
                            (t(lang, "pick_system"), pal.caution)
                        } else if removable(d) {
                            (t(lang, "d_removable"), pal.good)
                        } else {
                            (t(lang, "pick_internal"), pal.unknown)
                        };
                        ui.label(RichText::new(tag).small().strong().color(color));
                    });
                    // The block bar: one block per partition, as wide as it is big.
                    let total = d.size_bytes.max(d.partitions.iter().map(|p| p.size).sum::<u64>()).max(1) as f32;
                    let width = ui.available_width();
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::hover());
                    ui.painter().rect_filled(rect, 3.0, pal.stripe);
                    let mut x = rect.left();
                    let gap = 2.0;
                    let n = d.partitions.len() as f32;
                    let usable = (width - gap * (n - 1.0)).max(10.0);
                    for p in &d.partitions {
                        let w = (usable * p.size as f32 / total).max(8.0);
                        let seg = egui::Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(w.min(rect.right() - x).max(2.0), rect.height()));
                        x += w + gap;
                        let entry = entry_of(p, dirs);
                        let access = access_of(entry, dirs);
                        let base = self.fs_color(&p.fs);
                        let dim = if access == Access::None { 0.35 } else { 1.0 };
                        let tint = |c: Color32, a: f32| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (255.0 * a * dim) as u8);
                        ui.painter().rect_filled(seg, 3.0, tint(base, 0.30));
                        if let Some(used) = p.used {
                            let frac = (used as f32 / p.size.max(1) as f32).clamp(0.0, 1.0);
                            let filled = egui::Rect::from_min_size(seg.min, Vec2::new(seg.width() * frac, seg.height()));
                            ui.painter().rect_filled(filled, 3.0, tint(base, 0.85));
                        }
                        let selected = entry == Some(*idx) && entry.is_some();
                        if selected {
                            ui.painter().rect_stroke(seg, 3.0, Stroke::new(2.5_f32, pal.text), egui::StrokeKind::Outside);
                        }
                        let tip = format!("{} {} · {} · {}", p.name, p.label, p.fs, self.bytes_text(p.size));
                        let resp = ui.interact(seg, ui.id().with(("seg", &d.dev, &p.name)), Sense::click()).on_hover_text(tip);
                        if resp.clicked() {
                            if let Some(i) = entry {
                                *idx = i;
                            }
                        }
                    }
                    ui.add_space(4.0);
                    // The partitions, one per line.
                    for p in &d.partitions {
                        let entry = entry_of(p, dirs);
                        if let Some(i) = entry {
                            matched[i] = true;
                        }
                        let access = access_of(entry, dirs);
                        if access == Access::None && !show_none {
                            continue; // no file system: nothing to test
                        }
                        if let Some(i) = entry {
                            visible.push(i);
                        }
                        let (status, color) = match access {
                            Access::Ready => (t(lang, "pick_ok"), pal.good),
                            Access::Locked => (t(lang, "pick_locked"), pal.bad),
                            Access::Unmounted => (t(lang, "pick_unmounted"), pal.caution),
                            Access::None => (t(lang, "pick_none"), pal.muted),
                        };
                        let free = p.free.map(|f| format!(" · {} {}", self.bytes_text(f), t(lang, "col_free").to_lowercase())).unwrap_or_default();
                        let name = if p.label.is_empty() { p.name.clone() } else { format!("{} ({})", p.name, p.label) };
                        // Two short lines per partition, so it also fits in a half-width column.
                        let text = format!("{name}\n{} · {}{free}", if p.fs.is_empty() { "?" } else { &p.fs }, self.bytes_text(p.size));
                        let selected = entry.is_some() && entry == Some(*idx);
                        if pick_row(ui, selected, entry.is_some(), RichText::new(text).monospace().size(12.0), &pal) {
                            if let Some(i) = entry {
                                *idx = i;
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(format!("   {status}")).small().strong().color(color));
                            if access == Access::Unmounted {
                                // Mount it from here, like a file manager does.
                                if ui.small_button(t(lang, "bench_mount")).clicked() {
                                    let dev = PathBuf::from(format!("/dev/{}", p.name));
                                    match crate::bench_ui::mount_device(&dev) {
                                        Ok(dir) => {
                                            ui.ctx().data_mut(|d| d.remove::<String>(egui::Id::new("mount_msg")));
                                            mounted = Some(dir);
                                        }
                                        Err(e) => ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("mount_msg"), e)),
                                    }
                                }
                            }
                        });
                    }
                });
                ui.add_space(4.0);
            }
            // Folders that belong to no listed disk (the documents folder, other mounts).
            // Pick any folder by hand (like H2testw): below the drives, before the other folders.
            ui.add_space(2.0);
            if ui.button(t(lang, "pick_folder_btn")).clicked() {
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("pick_folder_req"), true));
            }
            ui.add_space(2.0);
            // Folders chosen by hand are always listed; the rest only when everything is shown.
            let others: Vec<usize> = (0..dirs.len())
                .filter(|i| !matched[*i] && !crate::bench_ui::is_device_path(&dirs[*i].0) && (all || self.custom_dirs.contains(&dirs[*i].0)))
                .collect();
            visible.extend(others.iter().cloned());
            if !shown_any {
                ui.label(RichText::new(t(lang, "pick_empty")).color(pal.muted));
            }
            if !others.is_empty() {
                ui.label(RichText::new(t(lang, "pick_others")).strong());
                for i in others {
                    let access = access_of(Some(i), dirs);
                    let label = crate::bench_ui::dir_label(lang, &dirs[i].1);
                    let short = label.split(" - ").next().unwrap_or(&label).to_string();
                    if pick_row(ui, *idx == i, true, RichText::new(short).monospace().size(12.5), &pal) {
                        *idx = i;
                    }
                    if access == Access::Locked {
                        ui.label(RichText::new(format!("   {}", t(lang, "pick_locked"))).small().strong().color(pal.bad));
                    }
                }
            }
        });

        // If the chosen entry is hidden by the filter, move to the first one that is shown.
        if !all && !visible.is_empty() && !visible.contains(idx) {
            *idx = visible[0];
        }
        // What the test will do with the chosen entry.
        if let Some((dir, _)) = dirs.get(*idx) {
            let (text, color) = self.pick_will(dir, dirs.get(*idx).map(|d| d.1.as_str()).unwrap_or(""), mode);
            egui::Frame::new().fill(color.gamma_multiply(0.18)).stroke(Stroke::new(1.0_f32, color)).corner_radius(6).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(text).color(pal.text));
            });
        } else {
            ui.label(RichText::new(t(lang, "bench_no_dirs")).color(pal.muted));
        }
        // Why a mount failed, under the list.
        if let Some(msg) = ui.ctx().data(|d| d.get_temp::<String>(egui::Id::new("mount_msg"))) {
            ui.label(RichText::new(msg).small().color(pal.bad));
        }
        (refresh, mounted)
    }

    /// The sentence that says what will happen, and its colour (green: nothing at risk).
    fn pick_will(&self, dir: &Path, label: &str, mode: PickMode) -> (String, Color32) {
        let lang = self.settings.language;
        let pal = self.pal();
        let shown = dir.display().to_string();
        if label.ends_with(crate::bench_ui::WHOLE) && !(mode == PickMode::FakeQuick && self.raw_target(dir).is_some()) {
            return (t(lang, "pick_will_whole").to_string(), pal.caution);
        }
        if label.ends_with(" [u]") && !(mode == PickMode::FakeQuick && self.raw_target(dir).is_some()) {
            return (t(lang, "pick_will_mount").to_string(), pal.caution);
        }
        if dir_label_locked(label) && !label.ends_with(" [u]") && !label.ends_with(crate::bench_ui::WHOLE) {
            return (t(lang, "bench_locked").to_string(), pal.bad);
        }
        if mode == PickMode::FakeQuick {
            if let Some((dev, _, unmount)) = self.raw_target(dir) {
                let parts = if unmount.is_empty() { "-".to_string() } else { unmount.join(", ") };
                return (t(lang, "pick_will_raw").replace("{dev}", &dev).replace("{parts}", &parts), pal.caution);
            }
        }
        let key = if mode == PickMode::Speed { "pick_will_speed" } else { "pick_will_files" };
        (t(lang, key).replace("{dir}", &shown), pal.good)
    }
}

/// A grid of blocks that fills as the fake-drive test goes: blue written, green checked, red wrong.
pub(crate) fn progress_blocks(ui: &mut egui::Ui, pal: &crate::theme::Palette, s: &crate::fakecheck::State, span_bytes: u64) {
    use crate::fakecheck::{Verdict, BLOCK};
    const COLS: usize = 50;
    const ROWS: usize = 3;
    const CELLS: usize = COLS * ROWS;
    let total = s.total.max(1) as f32;
    let written = s.written as f32 / total;
    let verified = if s.written > 0 { s.verified as f32 / s.written as f32 * written } else { 0.0 };
    let span_blocks = (span_bytes / BLOCK as u64).max(1) as f32;
    let mut red = [false; CELLS];
    if let Some(Verdict::Fake { real_bytes }) = &s.verdict {
        let from = (*real_bytes as f32 / span_bytes.max(1) as f32 * CELLS as f32).ceil() as usize;
        for r in red.iter_mut().skip(from.min(CELLS)) {
            *r = true;
        }
    }
    for b in &s.bad {
        let c = ((b.index as f32 / span_blocks) * CELLS as f32) as usize;
        red[c.min(CELLS - 1)] = true;
    }
    let width = ui.available_width();
    // Exactly as wide as the room there is (cell plus its 2-pixel gap, times the columns).
    let cell = (width / COLS as f32 - 2.0).clamp(2.0, 14.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(COLS as f32 * (cell + 2.0), ROWS as f32 * (cell + 2.0)), Sense::hover());
    let blue = pal.accent;
    for c in 0..CELLS {
        let pos = (c as f32 + 0.5) / CELLS as f32;
        let color = if red[c] && pos <= verified.max(if s.verdict.is_some() { 1.0 } else { 0.0 }) {
            pal.bad
        } else if pos <= verified {
            pal.good
        } else if pos <= written {
            blue
        } else {
            pal.stripe
        };
        let (col, row) = (c % COLS, c / COLS);
        let r = egui::Rect::from_min_size(rect.min + Vec2::new(col as f32 * (cell + 2.0), row as f32 * (cell + 2.0)), Vec2::splat(cell));
        ui.painter().rect_filled(r, 2.0, color);
    }
}

/// The live speed: the number now and a graph of the speeds so far (writing in blue, reading in
/// green), in MB/s.
pub(crate) fn speed_graph(ui: &mut egui::Ui, pal: &crate::theme::Palette, s: &crate::fakecheck::State, label: &str, legend: (&str, &str), decimal: impl Fn(String) -> String) {
    let (nw, nr) = (s.hist_write.len(), s.hist_read.len());
    if nw + nr < 2 && s.speed_now <= 0.0 {
        return;
    }
    if s.running() {
        ui.label(RichText::new(format!("{label}: {} MB/s", decimal(format!("{:.1}", s.speed_now)))).strong().size(16.0));
    }
    if nw + nr < 2 {
        return;
    }
    let max = s.hist_write.iter().chain(s.hist_read.iter()).cloned().fold(1.0f32, f32::max) * 1.1;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 80.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, pal.stripe);
    let n = (nw + nr).max(2) as f32;
    let point = |i: usize, v: f32| egui::pos2(rect.left() + width * i as f32 / (n - 1.0), rect.bottom() - 2.0 - (rect.height() - 4.0) * v / max);
    let line = |vals: &[f32], offset: usize, color: Color32| {
        let pts: Vec<egui::Pos2> = vals.iter().enumerate().map(|(i, v)| point(offset + i, *v)).collect();
        if pts.len() >= 2 {
            ui.painter().add(egui::Shape::line(pts, Stroke::new(1.8_f32, color)));
        }
    };
    line(&s.hist_write, 0, pal.accent);
    let orange = pal.second();
    line(&s.hist_read, nw.saturating_sub(1), orange);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("- {}", legend.0)).small().color(pal.accent));
        ui.label(RichText::new(format!("- {}", legend.1)).small().color(orange));
    });
    ui.painter().text(rect.left_top() + Vec2::new(4.0, 2.0), egui::Align2::LEFT_TOP, format!("{} MB/s", decimal(format!("{:.0}", max))), egui::FontId::proportional(10.0), pal.muted);
}
