//! Bounded transport queues. All producers run on the thread-mode executor.
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_sync::{
    blocking_mutex::raw::ThreadModeRawMutex as M, channel::Channel, signal::Signal, watch::Watch,
};
use wren_core::{AdvMode, DebounceEvent, HidReport, ProfileChoice, ScanMode, Search, SplitPace};
use wren_protocol::PowerState;
use wren_protocol::{
    MAX_RPC_PAYLOAD, RpcError, RpcRequest, RpcResponse, SplitCentralCommand, SplitPeripheralEvent,
};

pub type State<T> = Watch<M, T, 4>;
pub type Queue<T, const N: usize> = Channel<M, T, N>;
pub type Bytes = heapless::Vec<u8, MAX_RPC_PAYLOAD>;
pub static ADV: State<AdvMode> = State::new_with(AdvMode::Fast);
pub static SCAN: State<Search> = State::new_with(Search::both(ScanMode::Fast));
pub static HOST_TX: State<i8> = State::new_with(0);
pub static SPLIT_TX: State<i8> = State::new_with(-4);
pub static PACE: State<SplitPace> = State::new_with(SplitPace::ACTIVE);
/// The power tier, as the coordinator last computed it: this half's, or on a
/// dongle that of its halves.
pub static POWER_STATE: State<PowerState> = State::new_with(PowerState::Active);
pub static BATTERY: State<u8> = State::new_with(255);
/// Right (split peripheral) half's battery percentage; 255 while unknown.
/// A BLE host is told 0 once that half disconnects, as ZMK does.
pub static PERIPHERAL_BATTERY: State<u8> = State::new_with(255);
/// Selected HID destination; changing it does not disconnect the other hosts.
pub static PROFILE: State<ProfileChoice> = State::new_with(ProfileChoice::START);
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostCmd {
    /// Disconnect the host in this slot and revoke its bond and saved CCCDs.
    Clear(u8),
    /// Disconnect the host in this slot without erasing its bond.
    Disconnect(u8),
}
pub static HOST_CMD: Queue<HostCmd, 8> = Queue::new();
pub static DEBOUNCE: State<(u8, u8)> = State::new_with((1, 10));
pub static SAMPLE: Signal<M, ()> = Signal::new();
/// Depth of every HID report queue between the coordinator and a host link.
pub const HID_QUEUE: usize = 64;
pub static USB_HID: Queue<HidReport, HID_QUEUE> = Queue::new();
pub static BLE_HID: Queue<HidReport, HID_QUEUE> = Queue::new();

/// Queues `report` without blocking. A full queue means the host stopped
/// draining (suspended, or a link at its slowest); every report holds the
/// whole key state, so dropping the single oldest one loses at most an
/// intermediate state, never the in-flight keystrokes behind it. Returns
/// whether a report was dropped.
pub fn push_report<M2: embassy_sync::blocking_mutex::raw::RawMutex, const N: usize>(
    queue: &Channel<M2, HidReport, N>,
    report: HidReport,
) -> bool {
    let dropped = match queue.try_send(report) {
        Ok(()) => false,
        Err(embassy_sync::channel::TrySendError::Full(report)) => {
            let _ = queue.try_receive();
            let _ = queue.try_send(report);
            true
        }
    };
    crate::diag::hid_queue(queue.len(), dropped);
    dropped
}
pub static SPLIT_CMD: [Queue<SplitCentralCommand, 8>; 2] = [const { Queue::new() }; 2];
pub static SPLIT_OUT: Queue<SplitPeripheralEvent, 48> = Queue::new();
/// Capture timestamps at the matrix or radio boundary. A flash save may
/// suspend the coordinator without changing the order/timing of queued taps.
/// Deep enough that the split listener never waits on a busy coordinator
/// for a burst of batches plus reconciliation edges.
pub struct EventQueue(Queue<(u64, Event), 64>);
impl EventQueue {
    pub async fn send(&self, event: Event) {
        self.0
            .send((embassy_time::Instant::now().as_millis(), event))
            .await;
    }
    pub async fn receive(&self) -> Event {
        self.receive_timed().await.1
    }
    pub async fn receive_timed(&self) -> (u64, Event) {
        self.0.receive().await
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// The next event if one is already queued, without waiting.
    pub fn try_receive(&self) -> Option<Event> {
        self.0.try_receive().ok().map(|(_, event)| event)
    }
}
pub static EVENTS: EventQueue = EventQueue(Queue::new());
// USB device callbacks are synchronous: keep the latest configured state even if the
// event FIFO is full. No per-frame polling and no lost disconnect.
pub static USB_STATE: Signal<M, bool> = Signal::new();
pub enum Event {
    Local(DebounceEvent),
    /// Host profile slot and whether that link is connected and trusted.
    Host(u8, bool),
    /// Host profile slot that has just paired a computer, sent before its
    /// `Host(slot, true)`.
    Paired(u8),
    Split(u8, bool),
    Remote(u8, SplitPeripheralEvent),
    Command(SplitCentralCommand),
    SleepAckSent,
    Battery(u8, u16),
}
#[derive(Clone, Copy)]
pub enum Transport {
    Usb,
    Ble,
}
pub struct RpcCall {
    pub transport: Transport,
    pub token: u32,
    pub request: Result<RpcRequest, RpcError>,
}
pub struct RpcReply {
    pub payload: Bytes,
    pub bootloader: bool,
}
pub static RPC: Queue<RpcCall, 2> = Queue::new();
static REPLIES: [Signal<M, (u32, RpcReply)>; 2] = [const { Signal::new() }; 2];
static TOKEN: AtomicU32 = AtomicU32::new(0);
pub async fn rpc(transport: Transport, payload: &[u8]) -> RpcReply {
    let token = TOKEN.fetch_add(1, Ordering::Relaxed);
    RPC.send(RpcCall {
        transport,
        token,
        request: wren_protocol::decode_rpc_request(payload).map_err(|_| RpcError::CodecError),
    })
    .await;
    loop {
        let (id, reply) = REPLIES[transport as usize].wait().await;
        if id == token {
            return reply;
        }
    }
}
pub fn reply(transport: Transport, token: u32, response: &RpcResponse, bootloader: bool) {
    let mut buf = [0; MAX_RPC_PAYLOAD];
    let payload =
        Bytes::from_slice(wren_core::encode_response_or_error(response, &mut buf)).unwrap();
    REPLIES[transport as usize].signal((
        token,
        RpcReply {
            payload,
            bootloader,
        },
    ));
}

/// Between the coordinator, which knows what the keyboard is doing, and the
/// screen task, which shows it. Neither ever waits for the other: only the
/// newest state counts, and a full command queue drops the touch.
#[cfg(feature = "screen")]
pub mod screen {
    use super::{M, Queue, Signal};

    /// What to show, all but the names. The coordinator signals it
    /// whenever it changes, which can be on every key.
    pub static MODEL: Signal<M, wren_ui::Status> = Signal::new();
    /// Which design to show, how bright and the names on it, at boot and
    /// when the configuration changes.
    pub static LOOK: Signal<M, Look> = Signal::new();
    /// What the person asked for by touch, for the coordinator to do.
    pub static COMMANDS: Queue<wren_ui::Command, 8> = Queue::new();
    /// Host slots with a bond, bit `n` for slot `n`, whenever that changes.
    pub static BONDS: Signal<M, u8> = Signal::new();
    /// The pairing window open, in which a new host may pair in place of
    /// the bonded one, or `None`. Only the latest value counts, so it is
    /// never lost to a full queue; each opening has its own id, so a window
    /// closed and opened again is never mistaken for the same one.
    pub static PAIRING: Signal<M, Option<wren_core::OpenWindow>> = Signal::new();

    #[derive(Clone, PartialEq, Eq)]
    pub struct Look {
        /// Index into `wren_ui::SCREENS`.
        pub screen: u8,
        /// Backlight in percent.
        pub brightness: u8,
        /// Idle minutes until the backlight turns off; 0 keeps it on.
        pub off_after_min: u8,
        /// Names of layers and computers.
        pub names: wren_ui::Names,
    }
}
