//! Talking to the COSMIC compositor over Wayland.
//!
//! The protocols used here are only offered to clients that are not sandboxed,
//! so this must run on the host, not inside a Flatpak.

pub mod toplevels;
pub mod workspace;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cosmic_protocols::toplevel_info::v1::client::zcosmic_toplevel_handle_v1::{
    self, ZcosmicToplevelHandleV1,
};
use cosmic_protocols::toplevel_info::v1::client::zcosmic_toplevel_info_v1::{
    self, ZcosmicToplevelInfoV1,
};
use cosmic_protocols::toplevel_management::v1::client::zcosmic_toplevel_manager_v1::{
    self, ZcosmicToplevelManagerV1,
};
use cosmic_protocols::workspace::v2::client::zcosmic_workspace_handle_v2::{
    self, TilingState, ZcosmicWorkspaceHandleV2,
};
use cosmic_protocols::workspace::v2::client::zcosmic_workspace_manager_v2::{
    self, ZcosmicWorkspaceManagerV2,
};
use wayland_client::backend::ObjectId;
use wayland_client::protocol::{
    wl_output, wl_output::WlOutput, wl_registry, wl_registry::WlRegistry, wl_seat, wl_seat::WlSeat,
};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
    ext_foreign_toplevel_list_v1, ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1,
};
use wayland_protocols::ext::workspace::v1::client::{
    ext_workspace_group_handle_v1, ext_workspace_group_handle_v1::ExtWorkspaceGroupHandleV1,
    ext_workspace_handle_v1, ext_workspace_handle_v1::ExtWorkspaceHandleV1,
    ext_workspace_manager_v1, ext_workspace_manager_v1::ExtWorkspaceManagerV1,
};

use crate::Logger;

/// Handle of a window. Only valid for the [`Session`] it came from.
pub type WindowId = ObjectId;
/// Handle of a workspace. Only valid for the [`Session`] it came from.
pub type WorkspaceId = ObjectId;

const WS_ACTIVE: u32 = 1;
const TOP_ACTIVATED: u32 = 2;
/// Capability bit of `set_tiling_state` on `zcosmic_workspace_handle_v2`.
const CAP_SET_TILING: u32 = 0b10;

/// Position and size of a window, in the output's logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A window as the compositor sees it.
#[derive(Debug, Clone)]
pub struct Window {
    pub id: WindowId,
    pub app_id: String,
    pub title: String,
    /// Has keyboard focus. The compositor reports changes with a delay of up to 150 ms.
    pub activated: bool,
    pub workspaces: Vec<WorkspaceId>,
    pub geometry: Option<Geometry>,
}

/// A workspace as the compositor sees it.
#[derive(Debug, Clone)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: Option<String>,
    /// Position within its group. The last one is the empty spare.
    pub coordinates: Vec<u32>,
    pub active: bool,
    pub tiling: Option<bool>,
    pub pinned: bool,
    /// Index of the workspace group (one per display).
    pub group: usize,
}

struct GroupState {
    id: ObjectId,
    members: Vec<ObjectId>,
}

struct WorkspaceState {
    handle: ExtWorkspaceHandleV1,
    cosmic: Option<ZcosmicWorkspaceHandleV2>,
    caps: u32,
    flags: u32,
    public: Workspace,
}

struct WindowState {
    handle: ZcosmicToplevelHandleV1,
    foreign: ExtForeignToplevelHandleV1,
    closed: bool,
    /// Raw state flags as last reported; empty until the first report.
    reported: Vec<u32>,
    geometries: HashMap<ObjectId, Geometry>,
    public: Window,
}

#[derive(Default)]
struct State {
    registry: Option<WlRegistry>,
    globals: Vec<(u32, String, u32)>,
    ext_manager: Option<ExtWorkspaceManagerV1>,
    ws_manager: Option<ZcosmicWorkspaceManagerV2>,
    foreign_list: Option<ExtForeignToplevelListV1>,
    info: Option<ZcosmicToplevelInfoV1>,
    mgr: Option<ZcosmicToplevelManagerV1>,
    seat: Option<WlSeat>,
    groups: Vec<GroupState>,
    workspaces: Vec<WorkspaceState>,
    windows: Vec<WindowState>,
}

impl State {
    fn workspace(&self, id: &ObjectId) -> Option<&WorkspaceState> {
        self.workspaces.iter().find(|w| &w.public.id == id)
    }
    fn window(&self, id: &ObjectId) -> Option<&WindowState> {
        self.windows.iter().find(|w| &w.public.id == id)
    }
    fn window_mut(&mut self, id: &ObjectId) -> Option<&mut WindowState> {
        self.windows.iter_mut().find(|w| &w.public.id == id)
    }
}

/// A connection to the compositor, plus everything learned from it.
pub struct Session {
    queue: EventQueue<State>,
    state: State,
    deadline: Instant,
    // Declared last so that it is dropped after everything that talks through it.
    _conn: Connection,
}

fn u32s(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_ne_bytes(*c))
        .collect()
}

fn global(g: &[(u32, String, u32)], interface: &str) -> Option<(u32, u32)> {
    g.iter().find(|x| x.1 == interface).map(|x| (x.0, x.2))
}

impl Session {
    /// Connect to the compositor. Every later wait is capped by `budget` in total.
    pub fn connect(budget: Duration) -> Result<Self, String> {
        let conn = Connection::connect_to_env().map_err(|e| {
            format!("cannot reach the display ({e}); is this inside a graphical session?")
        })?;
        let mut queue = conn.new_event_queue::<State>();
        let qh = queue.handle();
        let mut state = State {
            registry: Some(conn.display().get_registry(&qh, ())),
            ..State::default()
        };
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("the compositor did not answer: {e}"))?;
        let reg = state.registry.clone().unwrap();

        let missing = [
            "ext_workspace_manager_v1",
            "zcosmic_workspace_manager_v2",
            "ext_foreign_toplevel_list_v1",
            "zcosmic_toplevel_info_v1",
            "zcosmic_toplevel_manager_v1",
            "wl_seat",
        ]
        .into_iter()
        .find(|i| global(&state.globals, i).is_none());
        if let Some(interface) = missing {
            return Err(format!(
                "this compositor does not offer {interface}; COSMIC is required"
            ));
        }

        if let Some((n, v)) = global(&state.globals, "ext_workspace_manager_v1") {
            state.ext_manager = Some(reg.bind::<ExtWorkspaceManagerV1, _, _>(n, v.min(1), &qh, ()));
        }
        if let Some((n, v)) = global(&state.globals, "zcosmic_workspace_manager_v2") {
            state.ws_manager =
                Some(reg.bind::<ZcosmicWorkspaceManagerV2, _, _>(n, v.min(2), &qh, ()));
        }
        if let Some((n, v)) = global(&state.globals, "ext_foreign_toplevel_list_v1") {
            state.foreign_list =
                Some(reg.bind::<ExtForeignToplevelListV1, _, _>(n, v.min(1), &qh, ()));
        }
        if let Some((n, v)) = global(&state.globals, "zcosmic_toplevel_info_v1") {
            state.info = Some(reg.bind::<ZcosmicToplevelInfoV1, _, _>(n, v.min(3), &qh, ()));
        }
        if let Some((n, v)) = global(&state.globals, "zcosmic_toplevel_manager_v1") {
            state.mgr = Some(reg.bind::<ZcosmicToplevelManagerV1, _, _>(n, v.min(4), &qh, ()));
        }
        // Window geometry is reported per output the client has bound.
        let outputs: Vec<(u32, u32)> = state
            .globals
            .iter()
            .filter(|x| x.1 == "wl_output")
            .map(|x| (x.0, x.2.min(4)))
            .collect();
        for (n, v) in outputs {
            let _: WlOutput = reg.bind(n, v, &qh, ());
        }
        if let Some((n, v)) = global(&state.globals, "wl_seat") {
            state.seat = Some(reg.bind::<WlSeat, _, _>(n, v.min(7), &qh, ()));
        }
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("the compositor did not answer: {e}"))?;
        Ok(Session {
            queue,
            state,
            deadline: Instant::now() + budget,
            _conn: conn,
        })
    }

    /// Send everything queued and wait until the compositor has processed it.
    pub fn roundtrip(&mut self) -> Result<(), String> {
        self.queue
            .roundtrip(&mut self.state)
            .map(|_| ())
            .map_err(|e| format!("the compositor did not answer: {e}"))
    }

    fn cap(&self, d: Duration) -> Duration {
        d.min(self.deadline.saturating_duration_since(Instant::now()))
    }

    /// Pump events until `condition` holds or `timeout` (never beyond the budget) passes.
    fn wait_until(&mut self, timeout: Duration, mut condition: impl FnMut(&State) -> bool) -> bool {
        let started = Instant::now();
        let timeout = self.cap(timeout);
        loop {
            if condition(&self.state) {
                return true;
            }
            if started.elapsed() > timeout {
                return false;
            }
            let _ = self.queue.roundtrip(&mut self.state);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait for the first full report of workspaces and windows.
    pub fn settle(&mut self) {
        for _ in 0..2 {
            let _ = self.queue.roundtrip(&mut self.state);
            std::thread::sleep(Duration::from_millis(20));
        }
        self.wait_until(Duration::from_millis(2500), |s| {
            let mut windows = s.windows.iter().filter(|w| !w.closed);
            let windows_ok = windows
                .all(|w| !w.reported.is_empty() && !w.public.workspaces.is_empty())
                && windows.next().is_none();
            windows_ok
                && s.workspaces
                    .iter()
                    .all(|w| !w.public.coordinates.is_empty() && w.public.tiling.is_some())
        });
    }

    /// Human-readable listing of workspaces and windows, for the `info` command.
    pub fn describe_all(&self) -> String {
        let mut out = String::new();
        for (i, group) in self.state.groups.iter().enumerate() {
            out.push_str(&format!("display {i}\n"));
            for member in &group.members {
                let Some(w) = self.state.workspace(member) else {
                    continue;
                };
                out.push_str(&format!(
                    "  workspace {:?} position {:?} active={} tiling={:?}\n",
                    w.public.name, w.public.coordinates, w.public.active, w.public.tiling
                ));
                for win in self
                    .state
                    .windows
                    .iter()
                    .filter(|w| !w.closed && w.public.workspaces.contains(member))
                {
                    out.push_str(&format!(
                        "    {:?} {:?} focus={} {:?}\n",
                        win.public.app_id,
                        win.public.title,
                        win.public.activated,
                        win.public.geometry
                    ));
                }
            }
        }
        out
    }
}

// ------------------------------------------------------------------ dispatch

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            state.globals.push((name, interface, version));
        }
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        _s: &mut Self,
        _p: &WlOutput,
        _e: wl_output::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _s: &mut Self,
        _p: &WlSeat,
        _e: wl_seat::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtWorkspaceManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _p: &ExtWorkspaceManagerV1,
        event: ext_workspace_manager_v1::Event,
        _d: &(),
        _c: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_workspace_manager_v1::Event::WorkspaceGroup { workspace_group } => {
                let id = workspace_group.id();
                if !state.groups.iter().any(|g| g.id == id) {
                    state.groups.push(GroupState {
                        id,
                        members: Vec::new(),
                    });
                }
            }
            ext_workspace_manager_v1::Event::Workspace { workspace } => {
                let id = workspace.id();
                if state.workspace(&id).is_none() {
                    state.workspaces.push(WorkspaceState {
                        cosmic: None,
                        caps: 0,
                        flags: 0,
                        public: Workspace {
                            id: id.clone(),
                            name: None,
                            coordinates: Vec::new(),
                            active: false,
                            tiling: None,
                            pinned: false,
                            group: usize::MAX,
                        },
                        handle: workspace.clone(),
                    });
                }
                if let Some(manager) = state.ws_manager.clone() {
                    if let Some(w) = state.workspaces.iter_mut().find(|w| w.public.id == id) {
                        if w.cosmic.is_none() {
                            w.cosmic = Some(manager.get_cosmic_workspace(&workspace, qh, ()));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    event_created_child!(
        State,
        ExtWorkspaceManagerV1,
        [
            ext_workspace_manager_v1::EVT_WORKSPACE_OPCODE => (ExtWorkspaceHandleV1, ()),
            ext_workspace_manager_v1::EVT_WORKSPACE_GROUP_OPCODE => (ExtWorkspaceGroupHandleV1, ()),
        ]
    );
}

impl Dispatch<ExtWorkspaceGroupHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtWorkspaceGroupHandleV1,
        event: ext_workspace_group_handle_v1::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
        let id = proxy.id();
        let Some(index) = state.groups.iter().position(|g| g.id == id) else {
            return;
        };
        match event {
            ext_workspace_group_handle_v1::Event::WorkspaceEnter { workspace } => {
                let member = workspace.id();
                if !state.groups[index].members.contains(&member) {
                    state.groups[index].members.push(member.clone());
                }
                if let Some(w) = state.workspaces.iter_mut().find(|w| w.public.id == member) {
                    w.public.group = index;
                }
            }
            ext_workspace_group_handle_v1::Event::WorkspaceLeave { workspace } => {
                let member = workspace.id();
                state.groups[index].members.retain(|m| m != &member);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtWorkspaceHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtWorkspaceHandleV1,
        event: ext_workspace_handle_v1::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
        let id = proxy.id();
        let Some(w) = state.workspaces.iter_mut().find(|w| w.public.id == id) else {
            return;
        };
        match event {
            ext_workspace_handle_v1::Event::Name { name } => w.public.name = Some(name),
            ext_workspace_handle_v1::Event::Coordinates { coordinates } => {
                w.public.coordinates = u32s(&coordinates)
            }
            ext_workspace_handle_v1::Event::State { state } => {
                w.flags = u32::from(state);
                w.public.active = w.flags & WS_ACTIVE != 0;
            }
            ext_workspace_handle_v1::Event::Capabilities { capabilities } => {
                w.caps = u32::from(capabilities)
            }
            _ => {}
        }
    }
}

impl Dispatch<ZcosmicWorkspaceManagerV2, ()> for State {
    fn event(
        _s: &mut Self,
        _p: &ZcosmicWorkspaceManagerV2,
        _e: zcosmic_workspace_manager_v2::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZcosmicWorkspaceHandleV2, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZcosmicWorkspaceHandleV2,
        event: zcosmic_workspace_handle_v2::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
        let is_this = |w: &&mut WorkspaceState| w.cosmic.as_ref() == Some(proxy);
        let Some(w) = state.workspaces.iter_mut().find(is_this) else {
            return;
        };
        match event {
            zcosmic_workspace_handle_v2::Event::Capabilities { capabilities } => {
                w.caps = u32::from(capabilities);
            }
            zcosmic_workspace_handle_v2::Event::TilingState { state } => {
                w.public.tiling = Some(u32::from(state) == 1);
            }
            zcosmic_workspace_handle_v2::Event::State { state } => {
                w.public.pinned = u32::from(state) & 1 != 0;
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(
        state: &mut Self,
        _p: &ExtForeignToplevelListV1,
        event: ext_foreign_toplevel_list_v1::Event,
        _d: &(),
        _c: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } = event {
            let Some(info) = state.info.clone() else {
                return;
            };
            let handle = info.get_cosmic_toplevel(&toplevel, qh, ());
            state.windows.push(WindowState {
                public: Window {
                    id: handle.id(),
                    app_id: String::new(),
                    title: String::new(),
                    activated: false,
                    workspaces: Vec::new(),
                    geometry: None,
                },
                handle,
                foreign: toplevel,
                closed: false,
                reported: Vec::new(),
                geometries: HashMap::new(),
            });
        }
    }

    event_created_child!(
        State,
        ExtForeignToplevelListV1,
        [ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ())]
    );
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ExtForeignToplevelHandleV1,
        event: ext_foreign_toplevel_handle_v1::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
        let Some(w) = state.windows.iter_mut().find(|w| w.foreign == *proxy) else {
            return;
        };
        match event {
            ext_foreign_toplevel_handle_v1::Event::Closed => w.closed = true,
            ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => w.public.app_id = app_id,
            ext_foreign_toplevel_handle_v1::Event::Title { title } => w.public.title = title,
            _ => {}
        }
    }
}

impl Dispatch<ZcosmicToplevelInfoV1, ()> for State {
    fn event(
        _s: &mut Self,
        _p: &ZcosmicToplevelInfoV1,
        _e: zcosmic_toplevel_info_v1::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZcosmicToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZcosmicToplevelHandleV1,
        event: zcosmic_toplevel_handle_v1::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
        let id = proxy.id();
        let Some(w) = state.window_mut(&id) else {
            return;
        };
        match event {
            zcosmic_toplevel_handle_v1::Event::State { state } => {
                w.reported = u32s(&state);
                w.public.activated = w.reported.contains(&TOP_ACTIVATED);
            }
            zcosmic_toplevel_handle_v1::Event::ExtWorkspaceEnter { workspace } => {
                let ws = workspace.id();
                if !w.public.workspaces.contains(&ws) {
                    w.public.workspaces.push(ws);
                }
            }
            zcosmic_toplevel_handle_v1::Event::ExtWorkspaceLeave { workspace } => {
                w.public.workspaces.retain(|x| x != &workspace.id());
            }
            zcosmic_toplevel_handle_v1::Event::Geometry {
                output,
                x,
                y,
                width,
                height,
            } => {
                let geo = Geometry {
                    x,
                    y,
                    width,
                    height,
                };
                w.geometries.insert(output.id(), geo);
                w.public.geometry = w.geometries.values().next().copied();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZcosmicToplevelManagerV1, ()> for State {
    fn event(
        _s: &mut Self,
        _p: &ZcosmicToplevelManagerV1,
        _e: zcosmic_toplevel_manager_v1::Event,
        _d: &(),
        _c: &Connection,
        _q: &QueueHandle<Self>,
    ) {
    }
}
