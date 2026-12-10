//! Workspaces: find the spare one, switch to it, switch tiling on.

use super::*;

impl Session {
    /// The display to act on: the one holding the focused window, or the only
    /// one with an active workspace if there is a single display.
    fn group_in_use(&self) -> Result<usize, String> {
        let focused = self
            .state
            .windows
            .iter()
            .find(|w| !w.closed && w.public.activated)
            .and_then(|w| w.public.workspaces.first().cloned())
            .and_then(|ws| self.state.workspace(&ws))
            .map(|w| w.public.group);
        let active: Vec<usize> = self
            .state
            .groups
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                g.members
                    .iter()
                    .any(|m| self.state.workspace(m).is_some_and(|w| w.public.active))
            })
            .map(|(i, _)| i)
            .collect();
        match (active.len(), focused) {
            (1, _) => Ok(active[0]),
            (_, Some(g)) if active.contains(&g) => Ok(g),
            _ => Err(format!(
                "cannot decide which display to use ({} candidates)",
                active.len()
            )),
        }
    }

    /// The empty workspace at the end of the list, which is how COSMIC models "a new workspace".
    pub fn trailing_workspace(&self) -> Result<Workspace, String> {
        let group = self.group_in_use()?;
        let mut best: Option<Workspace> = None;
        for member in &self.state.groups[group].members {
            let Some(w) = self.state.workspace(member) else {
                continue;
            };
            if best
                .as_ref()
                .is_none_or(|b| w.public.coordinates > b.coordinates)
            {
                best = Some(w.public.clone());
            }
        }
        best.ok_or_else(|| "the display has no workspaces".to_string())
    }

    pub fn is_empty(&self, ws: &WorkspaceId) -> bool {
        !self
            .state
            .windows
            .iter()
            .any(|w| !w.closed && w.public.workspaces.contains(ws))
    }

    /// Switch to a workspace.
    pub fn activate(&mut self, id: &WorkspaceId) -> Result<(), String> {
        let handle = self
            .state
            .workspace(id)
            .ok_or("the workspace disappeared")?
            .handle
            .clone();
        let manager = self
            .state
            .ext_manager
            .clone()
            .ok_or("the compositor offers no workspace protocol")?;
        handle.activate();
        // Requests are queued by the compositor and only applied on commit.
        manager.commit();
        if !self.wait_until(Duration::from_secs(2), |s| {
            s.workspace(id).is_some_and(|w| w.public.active)
        }) {
            return Err("the workspace did not become active".into());
        }
        Ok(())
    }

    /// Switch tiling on or off for a workspace.
    pub fn set_tiling(&mut self, id: &WorkspaceId, enabled: bool) -> Result<(), String> {
        self.wait_until(Duration::from_secs(2), |s| {
            s.workspace(id)
                .is_some_and(|w| w.caps != 0 && w.public.tiling.is_some())
        });
        let (handle, caps, current) = {
            let w = self
                .state
                .workspace(id)
                .ok_or("the workspace disappeared")?;
            (
                w.cosmic
                    .clone()
                    .ok_or("the compositor offers no tiling control")?,
                w.caps,
                w.public.tiling,
            )
        };
        if caps & CAP_SET_TILING == 0 {
            return Err("the compositor does not let clients change tiling".into());
        }
        if current == Some(enabled) {
            return Ok(());
        }
        handle.set_tiling_state(if enabled {
            TilingState::TilingEnabled
        } else {
            TilingState::FloatingOnly
        });
        if let Some(manager) = self.state.ext_manager.clone() {
            manager.commit();
        }
        if !self.wait_until(Duration::from_secs(2), |s| {
            s.workspace(id)
                .is_some_and(|w| w.public.tiling == Some(enabled))
        }) {
            return Err("tiling could not be changed".into());
        }
        Ok(())
    }
}
