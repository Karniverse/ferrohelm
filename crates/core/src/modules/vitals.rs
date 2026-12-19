//! Live system telemetry over SSE (`sysinfo`). Zero polling when no client is subscribed.

use crate::state::{AppState, unix_ms};
use axum::Router;
use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::get;
use serde::Serialize;
use std::convert::Infallible;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use sysinfo::{Components, Disks, Networks, System};
use tokio::sync::mpsc;

#[derive(Serialize)]
struct DiskEntry {
    name: String,
    mount_point: String,
    file_system: String,
    available_bytes: u64,
    total_bytes: u64,
}

#[derive(Serialize)]
struct VitalsPayload {
    timestamp_unix_ms: u64,
    cpu_usage_percent: f32,
    core_usage: Vec<f32>,
    memory_used_bytes: u64,
    memory_total_bytes: u64,
    swap_used_bytes: u64,
    swap_total_bytes: u64,
    load_avg: [f64; 3],
    uptime_secs: u64,
    net_rx_bps: u64,
    net_tx_bps: u64,
    disks: Vec<DiskEntry>,
    temperatures_c: Vec<(String, f32)>,
}

struct StreamGuard(AppState);
impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.active_streams.fetch_sub(1, Ordering::Relaxed);
        self.0.touch();
    }
}

fn collect(
    sys: &mut System,
    disks: &mut Disks,
    nets: &mut Networks,
    comps: &mut Components,
    prev_net: &mut Option<(u64, u64, Instant)>,
) -> VitalsPayload {
    sys.refresh_cpu_usage();
    sys.refresh_memory();
    disks.refresh(true);
    nets.refresh(true);
    comps.refresh(true);

    let now_inst = Instant::now();
    let (rx_tot, tx_tot) = nets
        .iter()
        .fold((0u64, 0u64), |(rx, tx), (_, d)| (rx + d.total_received(), tx + d.total_transmitted()));
    let (rx_bps, tx_bps) = match *prev_net {
        Some((prx, ptx, t0)) => {
            let dt = now_inst.duration_since(t0).as_secs_f64().max(0.1);
            (
                (rx_tot.saturating_sub(prx) as f64 / dt) as u64,
                (tx_tot.saturating_sub(ptx) as f64 / dt) as u64,
            )
        }
        None => (0, 0),
    };
    *prev_net = Some((rx_tot, tx_tot, now_inst));

    let load = System::load_average();
    let disk_entries = disks
        .iter()
        .map(|d| DiskEntry {
            name: d.name().to_string_lossy().into_owned(),
            mount_point: d.mount_point().to_string_lossy().into_owned(),
            file_system: d.file_system().to_string_lossy().into_owned(),
            available_bytes: d.available_space(),
            total_bytes: d.total_space(),
        })
        .collect();

    let temps = comps
        .iter()
        .filter_map(|c| c.temperature().map(|t| (c.label().to_string(), t)))
        .collect();

    VitalsPayload {
        timestamp_unix_ms: unix_ms(),
        cpu_usage_percent: sys.global_cpu_usage(),
        core_usage: sys.cpus().iter().map(|c| c.cpu_usage()).collect(),
        memory_used_bytes: sys.used_memory(),
        memory_total_bytes: sys.total_memory(),
        swap_used_bytes: sys.used_swap(),
        swap_total_bytes: sys.total_swap(),
        load_avg: [load.one, load.five, load.fifteen],
        uptime_secs: System::uptime(),
        net_rx_bps: rx_bps,
        net_tx_bps: tx_bps,
        disks: disk_entries,
        temperatures_c: temps,
    }
}

struct RxStream {
    rx: mpsc::Receiver<Result<Event, Infallible>>,
    _guard: StreamGuard,
}

impl futures_util::Stream for RxStream {
    type Item = Result<Event, Infallible>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

async fn stream(
    State(state): State<AppState>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    state.active_streams.fetch_add(1, Ordering::Relaxed);
    state.touch();
    let guard = StreamGuard(state.clone());

    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(4);
    let task_state = state.clone();
    std::thread::spawn(move || {
        let mut sys = System::new_all();
        let mut disks = Disks::new_with_refreshed_list();
        let mut nets = Networks::new_with_refreshed_list();
        let mut comps = Components::new_with_refreshed_list();
        let mut prev_net = None;

        // Short prime sleep so first CPU% reading is meaningful.
        std::thread::sleep(Duration::from_millis(200));

        loop {
            if tx.is_closed() {
                break;
            }
            let payload = collect(&mut sys, &mut disks, &mut nets, &mut comps, &mut prev_net);
            if let Ok(json) = serde_json::to_string(&payload) {
                if tx.blocking_send(Ok(Event::default().data(json))).is_err() {
                    break;
                }
                task_state.touch();
            }
            let wait_ms = task_state.vitals_interval_ms.load(Ordering::Relaxed).clamp(500, 30_000);
            let mut waited = 0u64;
            while waited < wait_ms {
                if tx.is_closed() {
                    return;
                }
                let step = (wait_ms - waited).min(100);
                std::thread::sleep(Duration::from_millis(step));
                waited += step;
            }
        }
    });

    Sse::new(RxStream { rx, _guard: guard }).keep_alive(KeepAlive::default())
}

pub fn router() -> Router<AppState> {
    Router::new().route("/vitals/stream", get(stream))
}
