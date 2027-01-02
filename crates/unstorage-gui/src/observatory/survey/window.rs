//! Native `winit` + `softbuffer` + `unuit_ui::Field` window loop for the unified
//! **U.N. Storage** Workbench, with single-instance window activation, persistent settings
//! and window geometry, draggable splitter, right-click context menu, Japanese font check,
//! wheel/pixel scrolling, drag-and-drop, and `--survey` / `--proposals` CLI arguments.

use super::super::i18n::{self, Msg};
use super::super::persistence::{self, InstanceStatus};
use super::*;
use std::{ffi::OsString, num::NonZeroU32, time::Duration};
use unuit_ui::{ImeAnchor, Key as FieldKey, Motion, Selection};
use winit::{
	application::ApplicationHandler,
	dpi::{LogicalSize, PhysicalPosition},
	event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
	event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
	keyboard::{Key, ModifiersState, NamedKey},
	window::{Icon, Window, WindowId},
};

type Win = Arc<Window>;

struct App {
	state: State,
	window: Option<Win>,
	surface: Option<softbuffer::Surface<Win, Win>>,
	proxy: EventLoopProxy<Answer>,
	fonts: Fonts,
	mouse: (f32, f32),
	mods: ModifiersState,
	remainder: f32,
	next: Instant,
	startup_targets: Vec<PathBuf>,
	skip_ime_enter: bool,
	ime_anchor: ImeAnchor,
}

impl App {
	fn paint(&mut self) -> Result<(), String> {
		let Some(win) = &self.window else {
			return Ok(());
		};
		let Some(surface) = &mut self.surface else {
			return Ok(());
		};
		let wh = win.inner_size();
		let dpi = win.scale_factor() as f32;
		let (Some(w), Some(h)) = (NonZeroU32::new(wh.width), NonZeroU32::new(wh.height)) else {
			return Ok(());
		};
		surface.resize(w, h).map_err(|e| e.to_string())?;
		let mut px = surface.buffer_mut().map_err(|e| e.to_string())?;
		let mut c = Canvas::new(&mut px, wh.width as usize, dpi, &mut self.fonts).map_err(|e| format!("{e:?}"))?;
		self.state.settle(&self.proxy);
		self.state.draw(&mut c, wh.width as f32 / dpi, wh.height as f32 / dpi, dpi);
		self.state.request_photos(&self.proxy);
		if let Some(job) = &self.state.job {
			win.set_title(&format!("{}   /   U.N. Storage", job.m.description()));
		} else {
			win.set_title(i18n::msg(Msg::WindowTitle));
		}
		px.present().map_err(|e| e.to_string())?;
		if let Some(at) = self.state.ime_spot {
			self.ime_anchor.place(win, at.x, at.y, at.h);
		} else {
			self.ime_anchor.reset();
		}
		Ok(())
	}

	fn capture_geometry(&mut self) {
		let Some(win) = &self.window else {
			return;
		};
		let scale = win.scale_factor() as f32;
		let sz = win.inner_size();
		let lw = (sz.width as f32 / scale).round();
		let lh = (sz.height as f32 / scale).round();
		let (px, py) = win
			.outer_position()
			.map_or((self.state.win_geometry.2, self.state.win_geometry.3), |pos| {
				(Some(pos.x), Some(pos.y))
			});
		if lw >= 960. && lh >= 560. {
			self.state.win_geometry = (Some(lw), Some(lh), px, py);
		}
	}

	fn handle_key_event(&mut self, event: &KeyEvent) {
		use Action::{
			Back, Close, CloseContextMenu, Copy, DirectDeleteSingle, Find, LaunchVolume, Load, Open, Row, Save, ShowLocations, Submit,
			ToggleCheck, Up,
		};
		let k = &event.logical_key;
		let s = &mut self.state;

		if self.skip_ime_enter {
			self.skip_ime_enter = false;
			if matches!(k, Key::Named(NamedKey::Enter)) {
				return;
			}
		}

		if s.editing.is_some() {
			if s.input.composing() {
				return;
			}
			if s.editing == Some(Action::Commands) {
				match k {
					Key::Named(NamedKey::ArrowUp) => {
						s.scroll(-1);
						return;
					}
					Key::Named(NamedKey::ArrowDown) => {
						s.scroll(1);
						return;
					}
					Key::Named(NamedKey::Enter) => {}
					_ => s.desk.offset = 0,
				}
			}
			let movement = match k {
				Key::Named(NamedKey::ArrowLeft) => Some(Motion::Left),
				Key::Named(NamedKey::ArrowRight) => Some(Motion::Right),
				Key::Named(NamedKey::Home) => Some(Motion::Home),
				Key::Named(NamedKey::End) => Some(Motion::End),
				_ => None,
			};
			if let Some(m) = movement {
				s.input.key(FieldKey::Move(m), self.mods.shift_key());
				return;
			}
			if self.mods.control_key()
				&& let Key::Character(ch) = k
			{
				match ch.to_ascii_lowercase().as_str() {
					"a" => {
						let _ = s.input.key(FieldKey::SelectAll, false);
					}
					"v" => {
						if let Ok(txt) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
							let _ = s.input.insert(txt.lines().next().unwrap_or(""));
						}
					}
					"z" => {
						s.input.undo();
					}
					"y" => {
						s.input.redo();
					}
					_ => {}
				}
				return;
			}
			match k {
				Key::Named(NamedKey::Enter) => s.act(Submit, &self.proxy),
				Key::Named(NamedKey::Escape) => s.act(Close, &self.proxy),
				Key::Named(NamedKey::Backspace) => {
					let _ = s.input.key(FieldKey::Backspace, false);
				}
				Key::Named(NamedKey::Delete) => {
					let _ = s.input.key(FieldKey::Delete, false);
				}
				Key::Named(NamedKey::Space) => {
					let _ = s.input.insert(" ");
				}
				_ => {
					if let Some(txt) = event.text.as_deref().filter(|t| !t.chars().any(char::is_control)) {
						let _ = s.input.insert(txt);
					}
				}
			}
			return;
		}

		if self.mods.control_key()
			&& let Key::Character(ch) = k
		{
			use unuit::controls::{Act, Edit, Input, STANDARD};
			let [letter] = ch.as_bytes() else { return };
			// Opening a snapshot and choosing a scan location are specific to this workspace.
			let a = match letter.to_ascii_lowercase() {
				b'k' if s.modal == ModalKind::None => Action::Commands,
				b'i' => Action::Invert,
				b'c' if self.mods.shift_key() => Action::CopyDetails,
				b'c' if self.mods.alt_key() => Action::CopyNames,
				b'o' => Load,
				b'l' => ShowLocations,
				key => match STANDARD.act(Input::main(char::from(key))) {
					Some(Act::Find) => Find,
					Some(Act::Save) => Save,
					Some(Act::Edit(Edit::Copy)) => Copy,
					_ => return,
				},
			};
			s.act(a, &self.proxy);
			return;
		}

		if s.context_menu.is_some() {
			if matches!(k, Key::Named(NamedKey::Escape)) {
				s.act(CloseContextMenu, &self.proxy);
			}
			return;
		}

		if s.modal != ModalKind::None {
			if matches!(k, Key::Named(NamedKey::Escape)) {
				s.act(Action::CloseOverlay, &self.proxy);
			}
			return;
		}

		if matches!(k, Key::Named(NamedKey::Enter))
			&& (self.mods.alt_key() || self.mods.control_key())
			&& matches!(s.active_tab, WorkspaceTab::Disk | WorkspaceTab::Explorer)
		{
			if !event.repeat
				&& s.job.is_none()
				&& let Some(d) = &s.data
				&& let Some(n) = if s.active_tab == WorkspaceTab::Disk {
					s.disc.picked()
				} else {
					s.selected
				} {
				let idx = n.0 as usize;
				if self.mods.alt_key() {
					let owner = d.t.owner_of(n).map_or_else(
						|| {
							if i18n::is_ja() {
								d.t.evidence[idx].explanation_ja()
							} else {
								d.t.evidence[idx].explanation()
							}
						},
						|o| o.label(i18n::is_ja()),
					);
					s.notice = format!(
						"{} · {} {} · {} {} · {}",
						d.name(n),
						library::tr("サイズ", "Size"),
						size(d.t.logical_bytes[idx]),
						library::tr("占有", "Allocated"),
						size(d.t.allocated_bytes[idx]),
						owner
					);
				} else if !d.t.is_virtual_guest_node(n)
					&& !d.hidden[idx]
					&& let Err(e) = unpm::open_document(&d.path(n))
				{
					s.notice = e;
				}
			}
			return;
		}
		#[cfg(windows)]
		if self.mods.control_key() && matches!(k, Key::Named(NamedKey::F5)) && s.modal == ModalKind::None {
			s.act(Action::RefreshNtfs, &self.proxy);
			return;
		}
		if matches!(k, Key::Named(NamedKey::F5))
			&& s.job.is_none()
			&& (s.active_tab == WorkspaceTab::Disk || s.active_tab == WorkspaceTab::Explorer && s.listing == Listing::Folders)
		{
			s.refresh_branch(&self.proxy);
			return;
		}
		if s.browsing() {
			if s.files.panel.is_some() {
				if matches!(k, Key::Named(NamedKey::Escape)) {
					s.act(Action::Files(library::Cmd::Close), &self.proxy);
				}
				return;
			}
			match k {
				Key::Named(NamedKey::F5) => {
					s.act(Action::Files(library::Cmd::Refresh), &self.proxy);
					return;
				}
				Key::Named(NamedKey::ArrowRight) if self.mods.alt_key() => {
					s.act(Action::Files(library::Cmd::Next), &self.proxy);
					return;
				}
				Key::Named(NamedKey::Delete | NamedKey::Space | NamedKey::Enter) if s.files.preview() => return,
				_ => {}
			}
		}
		if s.active_tab == WorkspaceTab::Disk && s.data.is_some() {
			match k {
				Key::Named(NamedKey::ArrowRight) if self.mods.alt_key() => {
					s.disc.travel(true);
					s.hover = None;
				}
				Key::Named(NamedKey::ArrowLeft) if self.mods.alt_key() => s.act(Back, &self.proxy),
				Key::Named(NamedKey::ArrowDown | NamedKey::ArrowRight) => s.scroll(1),
				Key::Named(NamedKey::ArrowUp | NamedKey::ArrowLeft) => s.scroll(-1),
				Key::Named(NamedKey::Space) if !event.repeat => {
					if let (Some(d), Some(n)) = (&s.data, s.disc.picked())
						&& s.may_check(d, n)
						&& !State::is_recycle_bin_node(d, n)
					{
						s.act(ToggleCheck(n), &self.proxy);
					}
				}
				Key::Named(NamedKey::Enter) => {
					if let Some(n) = s.disc.picked() {
						s.act(Action::DiscOpen(n), &self.proxy);
					}
				}
				Key::Named(NamedKey::Backspace | NamedKey::Escape) => s.act(Action::DiscUp, &self.proxy),
				_ => {}
			}
			return;
		}

		if s.active_tab != WorkspaceTab::Explorer {
			if matches!(k, Key::Named(NamedKey::Escape)) {
				s.act(Action::CloseOverlay, &self.proxy);
			}
			return;
		}

		match k {
			Key::Named(NamedKey::Space) if !s.selection.many.is_empty() => {
				if !event.repeat {
					let remove = s.selection.many.iter().all(|&id| s.is_node_staged(id));
					s.act(Action::Batch(!remove), &self.proxy);
				}
			}
			Key::Named(NamedKey::Delete) if !s.selection.many.is_empty() => s.act(Action::Batch(false), &self.proxy),
			Key::Named(NamedKey::Escape) if !s.selection.many.is_empty() => s.act(Action::ClearSelection, &self.proxy),
			Key::Named(NamedKey::ArrowLeft) if self.mods.alt_key() => s.act(Back, &self.proxy),
			Key::Named(NamedKey::Backspace | NamedKey::Escape) => s.act(Up, &self.proxy),
			Key::Named(key) if matches!(s.listing, Listing::Gone | Listing::Groups) => match key {
				NamedKey::PageDown => s.scroll(s.page.cast_signed()),
				NamedKey::PageUp => s.scroll(-s.page.cast_signed()),
				NamedKey::ArrowDown => s.scroll(1),
				NamedKey::ArrowUp => s.scroll(-1),
				_ => {}
			},
			Key::Named(NamedKey::ArrowLeft) => s.step_level(false),
			Key::Named(NamedKey::ArrowRight) => s.step_level(true),
			Key::Named(NamedKey::Space) => {
				if let (Some(d), Some(id)) = (&s.data, s.selected)
					&& s.may_check(d, id)
				{
					s.act(ToggleCheck(id), &self.proxy);
				}
			}
			Key::Named(NamedKey::Delete) => {
				if let (Some(d), Some(id)) = (&s.data, s.selected)
					&& s.may_check(d, id)
				{
					s.act(DirectDeleteSingle(id), &self.proxy);
				}
			}
			Key::Named(NamedKey::Enter) => {
				if let Some(id) = s.selected {
					s.act(Open(id), &self.proxy);
				} else if s.data.is_none() {
					s.act(LaunchVolume(0), &self.proxy);
				}
			}
			Key::Named(key) if !s.rows.is_empty() => {
				let comparison = if s.browsing() { s.files.comparison() } else { None };
				let rows = comparison.unwrap_or(&s.rows);
				let i = s.selected.and_then(|n| rows.iter().position(|&v| v == n)).unwrap_or(0);
				let j = match key {
					NamedKey::ArrowUp => i.saturating_sub(1),
					NamedKey::ArrowDown if s.selected.is_none() => {
						if comparison.is_some() {
							0
						} else {
							s.offset
						}
					}
					NamedKey::ArrowDown => i + 1,
					NamedKey::PageDown => i + s.page,
					NamedKey::PageUp => i.saturating_sub(s.page),
					NamedKey::Home => 0,
					NamedKey::End => rows.len() - 1,
					_ => return,
				};
				let id = rows[j.min(rows.len() - 1)];
				if self.mods.shift_key() && s.job.is_none() {
					s.select_row(id, self.mods.control_key(), true);
				} else {
					s.act(Row(id), &self.proxy);
				}
			}
			_ => {}
		}
	}
}

impl ApplicationHandler<Answer> for App {
	fn resumed(&mut self, el: &ActiveEventLoop) {
		if self.window.is_some() {
			return;
		}
		let init = (|| -> Result<(), String> {
			let win_icon = Icon::from_rgba(APP_ICON_64_RGBA.to_vec(), 64, 64).ok();
			let init_w = self.state.win_geometry.0.unwrap_or(1420.).clamp(1080., 3840.);
			let init_h = self.state.win_geometry.1.unwrap_or(854.).clamp(620., 2160.);
			let mut attrs = Window::default_attributes()
				.with_title(i18n::msg(Msg::WindowTitle))
				.with_window_icon(win_icon)
				.with_min_inner_size(LogicalSize::new(1080., 620.))
				.with_inner_size(LogicalSize::new(init_w, init_h));
			if let (Some(px), Some(py)) = (self.state.win_geometry.2, self.state.win_geometry.3)
				&& (-16000..=16000).contains(&px)
				&& (-16000..=16000).contains(&py)
			{
				attrs = attrs.with_position(PhysicalPosition::new(px, py));
			}
			let win = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
			self.state.os_light = matches!(win.theme(), Some(winit::window::Theme::Light));
			let ctx = softbuffer::Context::new(win.clone()).map_err(|e| e.to_string())?;
			self.surface = Some(softbuffer::Surface::new(&ctx, win.clone()).map_err(|e| e.to_string())?);
			self.window = Some(win);
			Ok(())
		})();
		if let Err(e) = init {
			eprintln!("{e}");
			el.exit();
			return;
		}

		let due_bus = self.proxy.clone();
		std::thread::spawn(move || {
			if let Some(store) = CustodyStore::for_user() {
				let report = store.release_due(super::current_unix_secs());
				// A changed item can become kept even when nothing was released.
				let _ = due_bus.send_event(Ok(Output::CustodyDue(report)));
			}
		});

		self.state.places.restore();
		if let Some(first) = self.startup_targets.first().cloned() {
			if let Some(prev) = self.startup_targets.get(1).cloned() {
				self.state
					.start(&self.proxy, format!("{} vs {}", first.display(), prev.display()), move |m| {
						let t = data::open_any_target(&first, m, FileTableUse::WhenAllowed)?;
						let old = data::open_any_target(&prev, m, FileTableUse::WhenAllowed)?;
						Ok(Output::Tree(Arc::new(Data::new(Arc::new(t), Some(&old), m)?)))
					});
			} else {
				self.state.launch_path(first, &self.proxy);
			}
		} else {
			self.state.open_last_record(&self.proxy);
		}
	}

	fn about_to_wait(&mut self, el: &ActiveEventLoop) {
		let wake = self.state.poll_places(&self.proxy);
		if self.state.job.is_some() || self.state.refresh.is_some() {
			if Instant::now() >= self.next {
				if let Some(w) = &self.window {
					w.request_redraw();
				}
				self.next = Instant::now() + Duration::from_millis(160);
			}
			el.set_control_flow(ControlFlow::WaitUntil(self.next));
		} else {
			el.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
		}
	}

	fn user_event(&mut self, el: &ActiveEventLoop, out: Answer) {
		if matches!(out, Ok(Output::ActivateWindow)) {
			if let Some(w) = &self.window {
				w.set_minimized(false);
				w.focus_window();
				w.request_redraw();
			}
			return;
		}
		let launch = matches!(out, Ok(Output::QuickFiles(..) | Output::Tree(_) | Output::VerifiedRecord(..)));
		if out.is_err() {
			self.state.files.compare_on_open = false;
		}
		self.state.finish(out);
		if launch && let Some(goal) = self.state.purpose.take() {
			self.state.act(Action::Purpose(goal), &self.proxy);
		}
		self.state.show_next_notice();
		if self.state.may_close() {
			self.capture_geometry();
			self.state.persist_settings();
			el.exit();
			return;
		}
		if let Some(w) = &self.window {
			w.set_title(i18n::msg(Msg::WindowTitle));
			w.request_redraw();
		}
	}

	fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
		let Some(w) = self.window.clone() else {
			return;
		};
		let scale = w.scale_factor() as f32;
		let (x, y) = self.mouse;
		match event {
			WindowEvent::RedrawRequested => {
				if let Err(e) = self.paint() {
					eprintln!("{e}");
					// A cleanup goes on without a picture; the next redraw tries again.
					if !self.state.is_busy_executing() {
						el.exit();
					}
				}
				return;
			}
			WindowEvent::CloseRequested => {
				if self.state.close_when_done() {
					w.request_redraw();
				} else if self.state.job.as_ref().is_some_and(|j| j.m.phase.load(Relaxed) == 5) {
					self.state.notice = "Saving .unsnap…".into();
				} else {
					self.capture_geometry();
					self.state.persist_settings();
					el.exit();
				}
				return;
			}
			WindowEvent::DroppedFile(p) => {
				if self.state.job.is_none() {
					if matches!(
						self.state.editing,
						Some(Action::Files(library::Cmd::Zip | library::Cmd::Reference | library::Cmd::Bench(_)))
					) {
						self.state.set_input_text(&p.display().to_string());
					} else if self.state.editing == Some(Action::Compare) {
						self.state.set_input_text(&p.display().to_string());
						self.state.submit(&self.proxy);
					} else {
						self.state.launch_path(p, &self.proxy);
					}
				}
			}
			WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
			WindowEvent::Focused(false) | WindowEvent::CursorLeft { .. } => {
				let s = &mut self.state;
				s.atlas.drag_offset = None;
				s.drag = None;
				s.press = None;
				s.click = None;
				s.hover = None;
				s.input.blur();
			}
			WindowEvent::CursorMoved { position, .. } => {
				let new = (position.x as f32 / scale, position.y as f32 / scale);
				self.mouse = new;
				let s = &mut self.state;
				if let Some(Action::Files(library::Cmd::Focus(index))) = s.press {
					s.focus_frame(index, new.0 - x, new.1 - y, true);
				} else if let Some(dx) = s.atlas.drag_offset {
					s.atlas.width = (new.0 - dx).clamp(230., (w.inner_size().width as f32 / scale - 744.).max(230.));
				} else if let Some(off) = s.drag {
					s.drag_to(new.1 - off);
				} else {
					let hot = s.hit(new.0, new.1);
					if s.hover == hot {
						return;
					}
					s.hover = hot;
				}
			}
			WindowEvent::MouseInput {
				button: MouseButton::Left,
				state,
				..
			} => {
				let s = &mut self.state;
				let hit = s.hit(x, y);
				if state == ElementState::Pressed {
					s.press = hit;
					s.begin_pan();
					s.atlas.drag_offset = (hit == Some(Action::ResizeMap)).then_some(if s.browsing() { 25. } else { 16. });
					if hit == Some(Action::Track)
						&& let Some((r, h)) = s.track
					{
						let top = r.y + (r.h - h) * s.offset as f32 / (s.count().saturating_sub(s.page).max(1)) as f32;
						let off = if (top..top + h).contains(&y) { y - top } else { h / 2. };
						s.drag = Some(off);
						s.drag_to(y - off);
					}
				} else {
					s.drag = None;
					if s.atlas.drag_offset.take().is_some() {
						s.persist_settings();
					}
					let pressed = s.press.take();
					if let Some(Action::Files(library::Cmd::Focus(index))) = pressed
						&& pressed == hit
					{
						s.focus_frame(index, x, y, false);
					}
					if let (Some(Action::Files(library::Cmd::Exclude(from))), Some(Action::Files(library::Cmd::Exclude(to)))) =
						(pressed, hit)
						&& from != to
						&& s.job.is_none()
					{
						s.notice = match s.files.redirect_row(from, to) {
							Ok(()) => library::tr("移動予定を変更しました。まだ移動していません。", "Plan updated. No files moved.").into(),
							Err(e) => e,
						};
					} else if let Some(Action::Row(n) | Action::DiscPick(n)) = pressed
						&& hit == Some(Action::ShowBasket)
						&& s.job.is_none()
					{
						s.click = None;
						if s.active_tab == WorkspaceTab::Explorer && s.selection.many.contains(&n) {
							s.act(Action::Batch(true), &self.proxy);
						} else if !s.is_target_or_branch_checked(n)
							&& s.data
								.as_ref()
								.is_some_and(|d| s.may_check(d, n) && !State::is_recycle_bin_node(d, n) && !State::is_vhdx_slack_node(d, n))
						{
							s.act(Action::ToggleCheck(n), &self.proxy);
						}
					} else if let Some(a) = pressed
						&& Some(a) == hit
					{
						if let Action::Files(library::Cmd::Order(col, false)) = a
							&& self.mods.shift_key()
						{
							s.act(Action::Files(library::Cmd::Order(col, true)), &self.proxy);
						} else if let Action::Row(n) | Action::DiscPick(n) = a
							&& s.active_tab == WorkspaceTab::Explorer
							&& (self.mods.control_key() || self.mods.shift_key())
							&& (matches!(a, Action::Row(_)) || s.rows.contains(&n))
							&& s.job.is_none()
						{
							s.click = None;
							s.select_row(n, self.mods.control_key(), self.mods.shift_key());
						} else {
							let action = s.pointer_action(a, x, y);
							s.act(action, &self.proxy);
						}
					}
				}
			}
			WindowEvent::MouseInput {
				button: MouseButton::Right,
				state: ElementState::Pressed,
				..
			} => {
				let s = &mut self.state;
				if s.modal == ModalKind::None
					&& s.job.is_none()
					&& let Some(action @ (Action::Row(n) | Action::DiscPick(n))) = s.hit(x, y)
				{
					s.act(action, &self.proxy);
					s.context_menu = Some(ContextMenuState { node: n, x, y });
				} else {
					s.context_menu = None;
				}
			}
			WindowEvent::MouseInput {
				button: MouseButton::Forward,
				state: ElementState::Pressed,
				..
			} if self.state.modal == ModalKind::None => {
				if self.state.browsing() {
					self.state.act(Action::Files(library::Cmd::Next), &self.proxy);
				} else if self.state.active_tab == WorkspaceTab::Disk {
					self.state.disc.travel(true);
					self.state.hover = None;
				}
			}
			WindowEvent::MouseInput {
				button: MouseButton::Back,
				state: ElementState::Pressed,
				..
			} if self.state.modal == ModalKind::None => self.state.act(Action::Back, &self.proxy),
			WindowEvent::MouseWheel { delta, .. } => {
				let s = &mut self.state;
				if s.modal == ModalKind::None && s.active_tab == WorkspaceTab::Explorer && s.data.is_some() && {
					let top = if s.browsing() { s.files.table_top() } else { draw::TOP };
					y < top || y >= top + s.page as f32 * draw::ROW || s.browsing() && s.files.panel.is_some()
				} {
					return;
				}
				self.remainder += match delta {
					MouseScrollDelta::LineDelta(_, v) => v * 3.,
					MouseScrollDelta::PixelDelta(p) => p.y as f32 / scale / draw::ROW,
				};
				let n = self.remainder.trunc();
				self.remainder -= n;
				s.press = None;
				s.click = None;
				if self.mods.control_key()
					&& s.editing.is_none()
					&& s.modal == ModalKind::None
					&& s.active_tab == WorkspaceTab::Disk
					&& s.job.is_none()
				{
					if n < 0. {
						s.act(Action::DiscUp, &self.proxy);
					} else if n > 0.
						&& let Some(Action::DiscPick(id)) = s.hit(x, y)
					{
						s.act(Action::DiscOpen(id), &self.proxy);
					}
				} else {
					s.scroll(-n as isize);
				}
			}
			WindowEvent::KeyboardInput {
				event,
				is_synthetic: false,
				..
			} if event.state == ElementState::Pressed => self.handle_key_event(&event),
			WindowEvent::Ime(ime) if self.state.editing.is_some() => match ime {
				Ime::Preedit(text, range) => {
					let _ = self
						.state
						.input
						.preedit(&text, range.map(|(anchor, caret)| Selection { anchor, caret }));
				}
				Ime::Commit(text) => {
					let _ = self.state.input.commit(&text);
					self.skip_ime_enter = true;
				}
				Ime::Disabled => self.state.input.blur(),
				Ime::Enabled => {}
			},
			WindowEvent::ThemeChanged(theme) => {
				self.state.os_light = matches!(theme, winit::window::Theme::Light);
			}
			WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
				let s = &mut self.state;
				s.drag = None;
				s.press = None;
				s.click = None;
			}
			_ => return,
		}
		w.set_ime_allowed(self.state.editing.is_some());
		w.request_redraw();
	}
}

pub fn run_with_args(raw_args: &[OsString]) -> Result<(), Box<dyn std::error::Error>> {
	let el = EventLoop::<Answer>::with_user_event().build()?;
	let proxy = el.create_proxy();

	let activate_proxy = proxy.clone();
	let _instance_guard = match persistence::acquire_single_instance(move || {
		let _ = activate_proxy.send_event(Ok(Output::ActivateWindow));
	}) {
		InstanceStatus::Primary(guard) => guard,
		InstanceStatus::ActivatedExisting => return Ok(()),
	};

	let mut fonts = Fonts::system().map_err(|e| format!("{e:?}"))?;
	fonts.tabular_digits(true);
	if fonts.missing("日本語あア").is_some() {
		i18n::set_japanese_font_available(false);
	}

	let mut state = State::default();
	state.load_persistent_state();

	let mut startup_targets = Vec::new();
	let mut idx = 0;
	while idx < raw_args.len() {
		let arg = &raw_args[idx];
		if arg == "--survey" || arg == "--overview" {
			// Compatibility flags accepted cleanly by the unified workbench
		} else if arg == "--candidates" {
			state.active_tab = WorkspaceTab::Suggestions;
		} else if arg == "--proposals" {
			idx += 1;
			if let Some(p) = raw_args.get(idx) {
				state.pending_proposals_path = Some(PathBuf::from(p));
			}
		} else {
			let p = PathBuf::from(arg);
			let abs = if p.is_absolute() { p } else { std::env::current_dir()?.join(p) };
			startup_targets.push(abs);
		}
		idx += 1;
	}

	let mut app = App {
		state,
		proxy,
		fonts,
		window: None,
		surface: None,
		mouse: (0., 0.),
		mods: ModifiersState::empty(),
		remainder: 0.,
		next: Instant::now(),
		startup_targets,
		skip_ime_enter: false,
		ime_anchor: ImeAnchor::default(),
	};
	el.run_app(&mut app)?;
	Ok(())
}
