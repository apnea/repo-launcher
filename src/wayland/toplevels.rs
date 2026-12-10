//! Windows: notice new ones, focus them, measure them.

use super::*;

/// New windows normally appear within a few hundred milliseconds.
const WAIT_FOR_WINDOW: Duration = Duration::from_secs(25);

impl Session {
    /// Ids of all open windows, to tell later ones apart.
    pub fn window_ids(&self) -> Vec<WindowId> {
        self.state
            .windows
            .iter()
            .filter(|w| !w.closed)
            .map(|w| w.public.id.clone())
            .collect()
    }

    pub fn window(&self, id: &WindowId) -> Option<Window> {
        self.state
            .window(id)
            .filter(|w| !w.closed)
            .map(|w| w.public.clone())
    }

    /// Wait for a window that is not in `before` and that `wanted` accepts.
    pub fn wait_for_new_window(
        &mut self,
        before: &[WindowId],
        on: &WorkspaceId,
        wanted: impl Fn(&Window) -> bool,
        what: &str,
        log: &mut Logger,
    ) -> Result<Window, String> {
        let find = |s: &State| -> Option<Window> {
            s.windows
                .iter()
                .filter(|w| {
                    !w.closed
                        && !before.contains(&w.public.id)
                        && w.public.workspaces.contains(on)
                        && wanted(&w.public)
                })
                .map(|w| w.public.clone())
                .next()
        };
        if !self.wait_until(WAIT_FOR_WINDOW, |s| find(s).is_some()) {
            let seen: Vec<String> = self
                .state
                .windows
                .iter()
                .filter(|w| !w.closed && !before.contains(&w.public.id))
                .map(|w| format!("{:?} {:?}", w.public.app_id, w.public.title))
                .collect();
            log.log(format!(
                "no new {what} window appeared on the workspace; other new windows: {seen:?}"
            ));
            return Err(format!("the {what} window did not appear"));
        }
        let window = find(&self.state).ok_or_else(|| format!("the {what} window vanished"))?;
        log.log(format!(
            "{what} window is up: {:?} {:?}",
            window.app_id, window.title
        ));
        Ok(window)
    }

    /// Make sure a window has keyboard focus.
    ///
    /// Returns `true` if it had focus without asking. Reports lag behind reality
    /// by up to 150 ms, so only a *positive* report can be trusted here.
    pub fn ensure_focused(&mut self, id: &WindowId, log: &mut Logger) -> Result<bool, String> {
        if self.wait_until(Duration::from_millis(1200), |s| {
            s.window(id).is_some_and(|w| w.public.activated)
        }) {
            return Ok(true);
        }
        log.log("window is not focused; asking for focus");
        self.send_activate(id)?;
        if self.wait_until(Duration::from_secs(2), |s| {
            s.window(id).is_some_and(|w| w.public.activated)
        }) {
            log.log("window focused on request");
            return Ok(false);
        }
        Err("the window could not be given focus".into())
    }

    /// Give keyboard focus back to a window, without trusting the focus reports.
    ///
    /// Right after another window appeared, this window may still *report* focus,
    /// so a report cannot tell whether asking is needed. Wait for the report to
    /// clear, then always ask.
    pub fn refocus(&mut self, id: &WindowId, log: &mut Logger) -> Result<(), String> {
        let cleared = self.wait_until(Duration::from_millis(1500), |s| {
            s.window(id).is_some_and(|w| !w.public.activated)
        });
        log.log(format!(
            "focus report caught up before re-focusing: {cleared}"
        ));
        self.send_activate(id)?;
        std::thread::sleep(Duration::from_millis(200));
        log.log("focus requested for the shell window");
        Ok(())
    }

    fn send_activate(&mut self, id: &WindowId) -> Result<(), String> {
        let (manager, seat, handle) = {
            let w = self.state.window(id).ok_or("the window disappeared")?;
            (
                self.state
                    .mgr
                    .clone()
                    .ok_or("the compositor offers no window control")?,
                self.state
                    .seat
                    .clone()
                    .ok_or("the compositor offers no seat")?,
                w.handle.clone(),
            )
        };
        manager.activate(&handle, &seat);
        // A round trip means the compositor has processed the request.
        self.roundtrip()
    }

    /// Wait until every window's geometry is known and has stopped changing.
    pub fn wait_for_geometry(&mut self, ids: &[WindowId]) -> Vec<Option<Geometry>> {
        let started = Instant::now();
        let mut last: Vec<Option<Geometry>> = Vec::new();
        let mut stable_since = Instant::now();
        loop {
            let now: Vec<Option<Geometry>> = ids
                .iter()
                .map(|id| self.window(id).and_then(|w| w.geometry))
                .collect();
            if now != last {
                last = now;
                stable_since = Instant::now();
            }
            let complete = ids
                .iter()
                .all(|id| self.window(id).is_some_and(|w| w.geometry.is_some()));
            if complete && stable_since.elapsed() > Duration::from_millis(1200) {
                break;
            }
            if started.elapsed() > self.cap(Duration::from_secs(10)) {
                break;
            }
            let _ = self.queue.roundtrip(&mut self.state);
            std::thread::sleep(Duration::from_millis(10));
        }
        ids.iter()
            .map(|id| self.window(id).and_then(|w| w.geometry))
            .collect()
    }
}
