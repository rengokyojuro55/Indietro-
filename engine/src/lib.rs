//! The app connects to this iPhone's *own* developer services through a loopback VPN (LocalDevVPN, 10.7.0.1) and a
//! remote pairing file made by idevice_pair, then plays a touch gesture into whatever app is in front, through
//! CoreDevice's HID service (iOS 27 or later, developer disk image mounted).
//!
//! The connection and HID code derive from TapFlow (MIT, https://github.com/Hilbert0619/TapFlow); the choice of the
//! port follows idevice_pair (MIT, https://github.com/jkcoxson/idevice_pair). Built on idevice (MIT).

mod gesture;
mod pairing;
mod stream;

use std::{
    ffi::{CStr, CString, c_char},
    net::IpAddr,
    sync::{
        Arc, Mutex as StdMutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use idevice::{
    IdeviceError, ReadWrite, RsdService,
    core_device::{
        DisplayServiceClient,
        hid::{
            DigitizerEdge, DigitizerEventType, DigitizerTarget, IndigoHidClient, TOUCHSCREEN_STATE_CONTACT,
            TOUCHSCREEN_STATE_RELEASE, UniversalHidServiceClient,
        },
    },
    mobile_image_mounter::ImageMounter,
    remote_pairing::{PeerDevice, RemotePairingClient, RpPairingFile, RpPairingSocket, connect_tls_psk_tunnel_native},
    rsd::RsdHandshake,
    tcp::{adapter::Adapter, handle::AdapterHandle},
};
use tokio::{net::TcpStream, runtime::Runtime, sync::Mutex, task::JoinHandle, time::timeout};

use gesture::{Kind, Variant};

const HID_SERVICE: &str = "com.apple.coredevice.hid.universalhidservice";
const INDIGO_SERVICE: &str = "com.apple.coredevice.hid.indigo";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const TUNNEL_TIMEOUT: Duration = Duration::from_secs(8);
const STREAM_TIMEOUT: Duration = Duration::from_secs(8);
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const SEND_TIMEOUT: Duration = Duration::from_secs(2);

const MISSING_IMAGE: &str = "manca l'immagine sviluppatore: apri Indietro e premi Prepara";

const OK: i32 = 0;
const FAILED: i32 = 1;
const NOT_SENT: i32 = 2;

// MARK: - State

/// The pairing connection the tunnel was opened from.
type Control = RemotePairingClient<RpPairingSocket<TcpStream>>;

struct Session {
    adapter: AdapterHandle,
    handshake: RsdHandshake,
    hid: Option<HidSession>,
    /// Kept open for as long as the tunnel, as idevice_pair does.
    _control: Control,
}

struct HidSession {
    display: DisplayServiceClient<Box<dyn ReadWrite>>,
    hid: UniversalHidServiceClient<Box<dyn ReadWrite>>,
    /// Read and discard the device's audio and video, so they don't pile up in memory.
    drains: Vec<JoinHandle<()>>,
    /// Video packets received: none means the stream isn't really running, and iOS drops the touches.
    packets: Arc<AtomicU64>,
}

/// Counts gestures: the stream closes only if no other gesture came after the one that scheduled the closing.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime")
    })
}

fn session() -> &'static Mutex<Option<Session>> {
    static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();
    SESSION.get_or_init(|| Mutex::new(None))
}

// MARK: - Logging and C helpers

type LogCallback = extern "C" fn(*const c_char);
static LOG: StdMutex<Option<LogCallback>> = StdMutex::new(None);

pub(crate) fn log(message: &str) {
    let callback = LOG.lock().ok().and_then(|guard| *guard);
    if let (Some(callback), Ok(text)) = (callback, CString::new(message.replace('\0', ""))) {
        callback(text.as_ptr());
    }
}

/// Lines of progress go to `callback`, from any thread.
#[unsafe(no_mangle)]
pub extern "C" fn in_set_log(callback: Option<LogCallback>) {
    if let Ok(mut guard) = LOG.lock() {
        *guard = callback;
    }
}

/// Frees a string returned by this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn in_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(unsafe { CString::from_raw(ptr) });
    }
}

unsafe fn string(ptr: *const c_char) -> Result<String, String> {
    if ptr.is_null() {
        return Err("missing argument".into());
    }
    unsafe { CStr::from_ptr(ptr) }.to_str().map(str::to_owned).map_err(|e| e.to_string())
}

unsafe fn put_string(out: *mut *mut c_char, text: &str) {
    if !out.is_null() {
        let text = CString::new(text.replace('\0', "")).unwrap_or_default();
        unsafe { *out = text.into_raw() };
    }
}

unsafe fn put<T>(out: *mut T, value: T) {
    if !out.is_null() {
        unsafe { *out = value };
    }
}

struct Failure {
    code: i32,
    message: String,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self { code: FAILED, message }
    }
}

fn not_sent(message: impl Into<String>) -> Failure {
    Failure { code: NOT_SENT, message: message.into() }
}

unsafe fn finish(result: Result<(), Failure>, error: *mut *mut c_char) -> i32 {
    match result {
        Ok(()) => OK,
        Err(failure) => {
            log(&format!("errore: {}", failure.message));
            unsafe { put_string(error, &failure.message) };
            failure.code
        }
    }
}

/// Awaits `future` for at most `limit`, and names the step in the error.
async fn step<T, E: std::fmt::Debug>(
    name: &str,
    limit: Duration,
    future: impl Future<Output = Result<T, E>>,
) -> Result<T, String> {
    match timeout(limit, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(format!("{name}: {e:?}")),
        Err(_) => Err(format!("{name}: nessuna risposta")),
    }
}

// MARK: - Connecting

/// Opens the CoreDevice tunnel to `host` with the RPPairing file at `pairing_path`, on the first port that works
/// among those Bonjour found (`services`) and the usual one. `used_port` gets that port.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn in_connect(
    pairing_path: *const c_char,
    host: *const c_char,
    services: *const c_char,
    used_port: *mut u16,
    error: *mut *mut c_char,
) -> i32 {
    let args = unsafe { (string(pairing_path), string(host), string(services)) };
    let result = runtime().block_on(async move {
        let (path, host, services) = (args.0?, args.1?, args.2?);
        let bytes = std::fs::read(&path).map_err(|e| format!("file di pairing: {e}"))?;
        let host: IpAddr = host.parse().map_err(|e| format!("indirizzo: {e}"))?;
        let mut file = RpPairingFile::from_bytes(&bytes)
            .map_err(|e| format!("serve un file \"Remote pairing\" (RPPairing), non Lockdown: {e:?}"))?;
        let alt_irk = file.alt_irk.clone().unwrap_or_default();
        let ports =
            gesture::ports(&services, |identifier, tag| PeerDevice::validate_auth_tag(&alt_irk, identifier, tag));

        disconnect().await;
        let mut last_error = String::new();
        for port in ports {
            match open_tunnel(host, port, &mut file).await {
                Ok((adapter, handshake, control)) => {
                    log(&format!("connesso su {host}:{port}, {} servizi", handshake.services.len()));
                    *session().lock().await = Some(Session { adapter, handshake, hid: None, _control: control });
                    return Ok(port);
                }
                Err(e) => {
                    log(&format!("porta {port}: {e}"));
                    last_error = e;
                }
            }
        }
        Err::<u16, Failure>(last_error.into())
    });
    let result = result.map(|port| unsafe { put(used_port, port) });
    unsafe { finish(result, error) }
}

async fn open_tunnel(
    host: IpAddr,
    port: u16,
    file: &mut RpPairingFile,
) -> Result<(AdapterHandle, RsdHandshake, Control), String> {
    let socket = step("connessione", CONNECT_TIMEOUT, TcpStream::connect((host, port))).await?;
    let mut client = RemotePairingClient::new(RpPairingSocket::new(socket), "Indietro");
    step("verifica del pairing", TUNNEL_TIMEOUT, client.connect(file, || async { String::new() })).await?;
    let tunnel_port = step("porta del tunnel", TUNNEL_TIMEOUT, client.create_tcp_listener()).await?;
    let socket = step("tunnel", CONNECT_TIMEOUT, TcpStream::connect((host, tunnel_port))).await?;
    let tunnel = step("TLS", TUNNEL_TIMEOUT, connect_tls_psk_tunnel_native(socket, client.encryption_key())).await?;

    let client_ip: IpAddr = tunnel.info.client_address.parse().map_err(|e| format!("indirizzo client: {e}"))?;
    let server_ip: IpAddr = tunnel.info.server_address.parse().map_err(|e| format!("indirizzo server: {e}"))?;
    let mtu = tunnel.info.mtu as usize;
    let rsd_port = tunnel.info.server_rsd_port;
    let mut adapter = Adapter::new(Box::new(tunnel.into_inner()), client_ip, server_ip);
    adapter.set_mss(mtu.saturating_sub(60));
    let mut adapter = adapter.to_async_handle();
    let rsd = step("RSD", TUNNEL_TIMEOUT, adapter.connect(rsd_port)).await?;
    let handshake = step("elenco servizi", TUNNEL_TIMEOUT, RsdHandshake::new(rsd)).await?;
    Ok((adapter, handshake, client))
}

async fn disconnect() {
    if let Some(mut old) = session().lock().await.take() {
        if let Some(hid) = old.hid.take() {
            end_hid(hid).await;
        }
        let _ = timeout(PROBE_TIMEOUT, old.adapter.close()).await;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn in_disconnect() {
    runtime().block_on(disconnect());
}

// MARK: - Status and developer disk image

/// The iOS version, whether Developer Mode is on, and whether the HID service is there (it is once the developer
/// disk image is mounted).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn in_status(
    version: *mut *mut c_char,
    developer_mode: *mut u8,
    hid_available: *mut u8,
    error: *mut *mut c_char,
) -> i32 {
    let result = runtime().block_on(async {
        let mut guard = session().lock().await;
        let s = guard.as_mut().ok_or_else(|| not_sent("non connesso"))?;
        let mut mounter =
            step("image mounter", TUNNEL_TIMEOUT, ImageMounter::connect_rsd(&mut s.adapter, &mut s.handshake)).await?;
        let mode = step("Modalità sviluppatore", TUNNEL_TIMEOUT, mounter.query_developer_mode_status()).await?;
        let version = s.handshake.properties.get("OSVersion").and_then(|v| v.as_string()).unwrap_or("").to_string();
        Ok::<_, Failure>((
            version,
            mode,
            s.handshake.services.contains_key(INDIGO_SERVICE) || s.handshake.services.contains_key(HID_SERVICE),
        ))
    });
    let result = result.map(|(text, mode, hid)| unsafe {
        put_string(version, &text);
        put(developer_mode, u8::from(mode));
        put(hid_available, u8::from(hid));
    });
    unsafe { finish(result, error) }
}

/// Mounts the personalized developer disk image. Reconnect afterwards: the list of services changes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn in_mount_ddi(
    image: *const c_char,
    manifest: *const c_char,
    trust_cache: *const c_char,
    error: *mut *mut c_char,
) -> i32 {
    let args = unsafe { (string(image), string(manifest), string(trust_cache)) };
    let result = runtime().block_on(async move {
        let image = std::fs::read(args.0?).map_err(|e| format!("Image.dmg: {e}"))?;
        let manifest = std::fs::read(args.1?).map_err(|e| format!("BuildManifest.plist: {e}"))?;
        let trust_cache = std::fs::read(args.2?).map_err(|e| format!("trust cache: {e}"))?;
        let mut guard = session().lock().await;
        let s = guard.as_mut().ok_or_else(|| not_sent("non connesso"))?;
        let chip_id = s
            .handshake
            .properties
            .get("UniqueChipID")
            .and_then(|v| v.as_unsigned_integer())
            .ok_or_else(|| "UniqueChipID mancante".to_string())?;
        let mut mounter =
            step("image mounter", TUNNEL_TIMEOUT, ImageMounter::connect_rsd(&mut s.adapter, &mut s.handshake)).await?;
        log("monto l'immagine sviluppatore (Apple deve firmarla)…");
        mounter
            .mount_personalized_rsd(&mut s.adapter, &mut s.handshake, image, trust_cache, &manifest, None, chip_id)
            .await
            .map_err(|e| format!("montaggio: {e:?}"))?;
        Ok::<_, Failure>(())
    });
    unsafe { finish(result, error) }
}

// MARK: - The gesture

async fn end_hid(hid: HidSession) {
    stop_stream(hid.display, hid.drains).await;
}

async fn stop_stream(mut display: DisplayServiceClient<Box<dyn ReadWrite>>, drains: Vec<JoinHandle<()>>) {
    for drain in drains {
        drain.abort();
    }
    if let Err(e) = step("chiusura del flusso", PROBE_TIMEOUT, display.stop_media_stream()).await {
        log(&e);
    }
}

/// Opens the screen stream, without which iOS drops the touches, and the HID service. An open pair is kept if it
/// still answers: reports are one-way, so a dead tunnel would swallow the gesture without an error.
async fn ensure_hid(s: &mut Session) -> Result<(), Failure> {
    if let Some(open) = s.hid.as_mut() {
        if step("HID", PROBE_TIMEOUT, open.hid.list_connected_services()).await.is_ok() {
            return Ok(());
        }
        if let Some(dead) = s.hid.take() {
            end_hid(dead).await;
        }
        return Err(not_sent("la connessione è caduta"));
    }
    if !s.handshake.services.contains_key(HID_SERVICE) {
        return Err(MISSING_IMAGE.to_string().into());
    }
    let started = timeout(STREAM_TIMEOUT, stream::start_screen_media_stream(&mut s.adapter, &mut s.handshake, 1)).await;
    let stream::ScreenMediaStream { client, audio_udp, video_udp } = match started {
        Ok(Ok(stream)) => stream,
        Ok(Err(e)) => return Err(not_sent(e)),
        Err(_) => return Err(not_sent("flusso dello schermo: nessuna risposta")),
    };
    let packets = Arc::new(AtomicU64::new(0));
    let counter = packets.clone();
    let drains = vec![
        tokio::spawn(async move { while audio_udp.recv().await.is_ok() {} }),
        tokio::spawn(async move {
            while video_udp.recv().await.is_ok() {
                counter.fetch_add(1, Ordering::Relaxed);
            }
        }),
    ];
    // Until video flows the stream isn't running yet; then backboardd needs a moment to match the HID surfaces to it.
    for _ in 0..20 {
        if packets.load(Ordering::Relaxed) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    let hid =
        step("servizio HID", TUNNEL_TIMEOUT, UniversalHidServiceClient::connect_rsd(&mut s.adapter, &mut s.handshake))
            .await;
    let hid = match hid {
        Ok(hid) => hid,
        Err(e) => {
            stop_stream(client, drains).await;
            return Err(not_sent(e));
        }
    };
    s.hid = Some(HidSession { display: client, hid, drains, packets });
    log("HID pronto");
    Ok(())
}

/// What a touch can do: contact at a point, or lift.
enum Phase {
    Start,
    Move,
    Lift,
}

/// Sends Indigo events, the route pymobiledevice3 uses for taps and drags on iOS 27 without a media stream.
struct Indigo {
    client: IndigoHidClient<Box<dyn ReadWrite>>,
    edge: DigitizerEdge,
}

trait Finger {
    async fn send(&mut self, phase: Phase, x: f32, y: f32) -> Result<(), IdeviceError>;
}

impl Finger for Indigo {
    async fn send(&mut self, phase: Phase, x: f32, y: f32) -> Result<(), IdeviceError> {
        let event = match phase {
            Phase::Start => DigitizerEventType::Start,
            Phase::Move => DigitizerEventType::Position,
            Phase::Lift => DigitizerEventType::End,
        };
        self.client.send_digitizer((x.into(), y.into()), None, event, self.edge, DigitizerTarget::MainScreen).await
    }
}

impl Finger for UniversalHidServiceClient<Box<dyn ReadWrite>> {
    async fn send(&mut self, phase: Phase, x: f32, y: f32) -> Result<(), IdeviceError> {
        let state = match phase {
            Phase::Start | Phase::Move => TOUCHSCREEN_STATE_CONTACT,
            Phase::Lift => TOUCHSCREEN_STATE_RELEASE,
        };
        self.send_touchscreen(state, gesture::units(x), gesture::units(y), None).await
    }
}

async fn play(finger: &mut impl Finger, samples: &[(f32, f32)]) -> Result<(), Failure> {
    let mut last = None;
    for &(x, y) in samples {
        let phase = if last.is_none() { Phase::Start } else { Phase::Move };
        if let Err(e) = step("tocco", SEND_TIMEOUT, finger.send(phase, x, y)).await {
            // Nothing sent: safe to reconnect and retry. Otherwise lift the finger and give up, or a retry could
            // go back twice.
            let Some((x, y)) = last else { return Err(not_sent(e)) };
            let _ = timeout(SEND_TIMEOUT, finger.send(Phase::Lift, x, y)).await;
            return Err(e.into());
        }
        last = Some((x, y));
        tokio::time::sleep(Duration::from_millis(gesture::SAMPLE_MS)).await;
    }
    if let Some((x, y)) = last {
        step("rilascio", SEND_TIMEOUT, finger.send(Phase::Lift, x, y)).await?;
    }
    Ok(())
}

async fn play_indigo(s: &mut Session, variant: Variant, samples: &[(f32, f32)]) -> Result<(), Failure> {
    // A connection per gesture: opening one takes a round trip, so it also shows that the tunnel is alive.
    let client =
        step("servizio dei tocchi", CONNECT_TIMEOUT, IndigoHidClient::connect_rsd(&mut s.adapter, &mut s.handshake))
            .await
            .map_err(not_sent)?;
    let edge = if variant.left_edge { DigitizerEdge::Left } else { DigitizerEdge::None };
    let mut finger = Indigo { client, edge };
    play(&mut finger, samples).await?;
    // The device handles events asynchronously: closing at once can lose the last one.
    tokio::time::sleep(Duration::from_millis(100)).await;
    Ok(())
}

async fn play_raw(s: &mut Session, samples: &[(f32, f32)]) -> Result<(), Failure> {
    ensure_hid(s).await?;
    let open = s.hid.as_mut().ok_or_else(|| not_sent("HID chiuso"))?;
    let result = play(&mut open.hid, samples).await;
    log(&format!("pacchetti video ricevuti: {}", open.packets.load(Ordering::Relaxed)));
    result
}

/// Plays one "back" gesture in the app in front, in the way `variant` says (an index of `gesture::VARIANTS`). The
/// media stream, for the variants that need it, stays open for `idle_seconds` after the last gesture.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn in_back(
    kind: u8,
    variant: u8,
    x: f32,
    y: f32,
    idle_seconds: u32,
    error: *mut *mut c_char,
) -> i32 {
    let result = runtime().block_on(async move {
        let kind = Kind::from_raw(kind).ok_or_else(|| "gesto sconosciuto".to_string())?;
        let variant = *gesture::VARIANTS.get(usize::from(variant)).ok_or_else(|| "metodo sconosciuto".to_string())?;
        let samples = gesture::samples(kind, x, y, variant.start);
        let mut guard = session().lock().await;
        let s = guard.as_mut().ok_or_else(|| not_sent("non connesso"))?;
        if !variant.raw_reports {
            if !s.handshake.services.contains_key(INDIGO_SERVICE) {
                return Err(MISSING_IMAGE.to_string().into());
            }
            return play_indigo(s, variant, &samples).await;
        }
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let result = play_raw(s, &samples).await;
        drop(guard);
        tokio::spawn(close_when_idle(generation, Duration::from_secs(idle_seconds.into())));
        result
    });
    unsafe { finish(result, error) }
}

async fn close_when_idle(generation: u64, idle: Duration) {
    tokio::time::sleep(idle).await;
    let mut guard = session().lock().await;
    if GENERATION.load(Ordering::SeqCst) != generation {
        return;
    }
    if let Some(hid) = guard.as_mut().and_then(|s| s.hid.take()) {
        end_hid(hid).await;
        log("flusso chiuso per inattività");
    }
}
