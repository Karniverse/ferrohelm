//! Live system telemetry over SSE (`/api/vitals/stream`) + one-shot snapshot fallback
//! (`/api/vitals/snapshot`). Zero polling when no client is connected.

use crate::state::{AppState, unix_ms};
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::get;
use serde::Serialize;
use std::convert::Infallible;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use sysinfo::{Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, RefreshKind, System};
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

#[inline]
fn fin32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

#[inline]
fn fin64(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

fn new_light_system() -> System {
    // Only refresh CPU + memory — avoids scanning every /proc/<pid> directory on Linux.
    System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::everything())
            .with_memory(MemoryRefreshKind::everything()),
    )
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
        .filter_map(|c| {
            c.temperature()
                .filter(|t| t.is_finite())
                .map(|t| (c.label().to_string(), t))
        })
        .collect();

    VitalsPayload {
        timestamp_unix_ms: unix_ms(),
        cpu_usage_percent: fin32(sys.global_cpu_usage()),
        core_usage: sys.cpus().iter().map(|c| fin32(c.cpu_usage())).collect(),
        memory_used_bytes: sys.used_memory(),
        memory_total_bytes: sys.total_memory(),
        swap_used_bytes: sys.used_swap(),
        swap_total_bytes: sys.total_swap(),
        load_avg: [fin64(load.one), fin64(load.five), fin64(load.fifteen)],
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

async fn snapshot() -> Json<VitalsPayload> {
    let payload = tokio::task::spawn_blocking(|| {
        let mut sys = new_light_system();
        let mut disks = Disks::new_with_refreshed_list();
        let mut nets = Networks::new_with_refreshed_list();
        let mut comps = Components::new_with_refreshed_list();
        let mut prev_net = None;
        let _ = collect(&mut sys, &mut disks, &mut nets, &mut comps, &mut prev_net);
        std::thread::sleep(Duration::from_millis(220));
        collect(&mut sys, &mut disks, &mut nets, &mut comps, &mut prev_net)
    })
    .await
    .unwrap_or_else(|_| VitalsPayload {
        timestamp_unix_ms: unix_ms(),
        cpu_usage_percent: 0.0,
        core_usage: vec![],
        memory_used_bytes: 0,
        memory_total_bytes: 0,
        swap_used_bytes: 0,
        swap_total_bytes: 0,
        load_avg: [0.0, 0.0, 0.0],
        uptime_secs: 0,
        net_rx_bps: 0,
        net_tx_bps: 0,
        disks: vec![],
        temperatures_c: vec![],
    });
    Json(payload)
}

async fn stream(State(state): State<AppState>) -> impl IntoResponse {
    state.active_streams.fetch_add(1, Ordering::Relaxed);
    state.touch();
    let guard = StreamGuard(state.clone());

    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(4);
    let task_state = state.clone();
    std::thread::spawn(move || {
        // Flush headers immediately for browsers and reverse proxies (Nginx/Caddy).
        let _ = tx.blocking_send(Ok(Event::default().comment("connected")));

        let mut sys = new_light_system();
        let mut disks = Disks::new_with_refreshed_list();
        let mut nets = Networks::new_with_refreshed_list();
        let mut comps = Components::new_with_refreshed_list();
        let mut prev_net = None;

        // Prime CPU/network counters for meaningful first delta.
        let _ = collect(&mut sys, &mut disks, &mut nets, &mut comps, &mut prev_net);
        std::thread::sleep(Duration::from_millis(220));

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

    let mut resp = Sse::new(RxStream { rx, _guard: guard })
        .keep_alive(KeepAlive::default())
        .into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    h.insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    resp
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/vitals/snapshot", get(snapshot))
        .route("/vitals/stream", get(stream))
}
