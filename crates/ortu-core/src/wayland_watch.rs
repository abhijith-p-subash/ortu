//! Counts Wayland clipboard changes through wlr-data-control, so the listener
//! only reads the clipboard when there is something new.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, QueueHandle};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_offer_v1::ZwlrDataControlOfferV1,
};

#[derive(Default)]
struct Shared {
    changes: AtomicU64,
    stopped: AtomicBool,
}

pub struct ClipboardWatch(Arc<Shared>);

impl ClipboardWatch {
    /// `None` outside Wayland or when the compositor lacks wlr-data-control.
    pub fn start() -> Option<Self> {
        let connection = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection).ok()?;
        let handle = queue.handle();

        let manager: ZwlrDataControlManagerV1 = globals.bind(&handle, 1..=2, ()).ok()?;
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).ok()?;
        manager.get_data_device(&seat, &handle, ());

        let shared = Arc::new(Shared::default());
        let mut state = State(shared.clone());
        queue.roundtrip(&mut state).ok()?;

        thread::spawn(move || {
            while queue.blocking_dispatch(&mut state).is_ok() {}
            state.0.stopped.store(true, Ordering::Relaxed);
        });
        Some(Self(shared))
    }

    /// Changes seen so far, or `None` once the connection is gone.
    pub fn generation(&self) -> Option<u64> {
        if self.0.stopped.load(Ordering::Relaxed) {
            return None;
        }
        Some(self.0.changes.load(Ordering::Relaxed))
    }
}

struct State(Arc<Shared>);

impl Dispatch<ZwlrDataControlDeviceV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_data_control_device_v1::Event;
        // Offers are only a change signal here; release them right away.
        match event {
            Event::Selection { id } => {
                state.0.changes.fetch_add(1, Ordering::Relaxed);
                if let Some(offer) = id {
                    offer.destroy();
                }
            }
            Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
            Event::Finished => state.0.stopped.store(true, Ordering::Relaxed),
            _ => {}
        }
    }

    event_created_child!(State, ZwlrDataControlDeviceV1, [
        zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
    ]);
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as wayland_client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ignore ZwlrDataControlOfferV1);
delegate_noop!(State: ZwlrDataControlManagerV1);
