//! Creates the pairing file on the iPhone itself. From iOS 27 a device can start the pairing: the app advertises
//! itself as a "pairable host", as idevice_pair does over Wi-Fi, and the user picks it in Settings → Privacy &
//! Security → Developer Mode.

use std::{ffi::c_char, net::Ipv4Addr, sync::Mutex, time::Duration};

use idevice::remote_pairing::{PairableHost, PairableHostInfo, RpPairingFile, RpPairingSocket};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::timeout,
};

use crate::{Failure, finish, log, put, put_string, runtime, string};

/// iOS treats the host as a computer, so this has to be a Mac's identifier.
const MODEL: &str = "Mac17,7";
const WAIT: Duration = Duration::from_secs(600);
const EXCHANGE: Duration = Duration::from_secs(120);

struct Pending {
    listener: TcpListener,
    info: PairableHostInfo,
    file: RpPairingFile,
    cancelled: oneshot::Receiver<()>,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static CANCEL: Mutex<Option<oneshot::Sender<()>>> = Mutex::new(None);

/// Starts listening. The caller then advertises `_remotepairing-pairable-host._tcp` over Bonjour with the returned
/// name, port and TXT records ("key\tvalue" lines), and calls `in_pair_accept`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn in_pair_prepare(
    name: *const c_char,
    service_name: *mut *mut c_char,
    records: *mut *mut c_char,
    port: *mut u16,
    error: *mut *mut c_char,
) -> i32 {
    let name = unsafe { string(name) };
    let result = runtime().block_on(async move { prepare(&name?).await.map_err(Failure::from) });
    let result = result.map(|(id, text, number)| unsafe {
        put_string(service_name, &id);
        put_string(records, &text);
        put(port, number);
    });
    unsafe { finish(result, error) }
}

async fn prepare(name: &str) -> Result<(String, String, u16), String> {
    in_pair_cancel();
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await.map_err(|e| format!("ascolto: {e}"))?;
    let port = listener.local_addr().map_err(|e| format!("ascolto: {e}"))?.port();
    let file = RpPairingFile::generate(name);
    let mut info = PairableHostInfo::generate(name, MODEL);
    // The app can't show a code while Settings is in front.
    info.allows_pinless_pairing = true;
    let id = file.identifier().to_string();
    let records: Vec<String> = info.mdns_txt_records(&id).into_iter().map(|(k, v)| format!("{k}\t{v}")).collect();

    let (cancel, cancelled) = oneshot::channel();
    if let (Ok(mut pending), Ok(mut slot)) = (PENDING.lock(), CANCEL.lock()) {
        *pending = Some(Pending { listener, info, file, cancelled });
        *slot = Some(cancel);
    }
    Ok((id, records.join("\n"), port))
}

/// Waits for this iPhone to pair (up to ten minutes) and writes the file to `path`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn in_pair_accept(path: *const c_char, error: *mut *mut c_char) -> i32 {
    let path = unsafe { string(path) };
    let result = runtime().block_on(async move {
        let path = path?;
        let pending = PENDING.lock().ok().and_then(|mut p| p.take());
        let Some(Pending { listener, info, file, cancelled }) = pending else {
            return Err(Failure::from("abbinamento non avviato".to_string()));
        };
        let bytes = tokio::select! {
            result = timeout(WAIT, accept(listener, info, file)) => {
                result.unwrap_or_else(|_| Err("tempo scaduto".to_string()))?
            }
            _ = cancelled => return Err("abbinamento annullato".to_string().into()),
        };
        std::fs::write(path, bytes).map_err(|e| format!("salvataggio: {e}"))?;
        Ok(())
    });
    unsafe { finish(result, error) }
}

/// Stops a pairing that's waiting, if there is one.
#[unsafe(no_mangle)]
pub extern "C" fn in_pair_cancel() {
    if let Ok(mut pending) = PENDING.lock() {
        *pending = None;
    }
    if let Some(cancel) = CANCEL.lock().ok().and_then(|mut slot| slot.take()) {
        let _ = cancel.send(());
    }
}

async fn accept(listener: TcpListener, info: PairableHostInfo, mut file: RpPairingFile) -> Result<Vec<u8>, String> {
    let stream = loop {
        let (stream, peer) = listener.accept().await.map_err(|e| format!("ascolto: {e}"))?;
        if is_this_device(&stream) {
            break stream;
        }
        // Another iPhone on the network can see the advertisement too.
        log(&format!("rifiutata la richiesta di un altro dispositivo ({peer})"));
    };
    log("questo iPhone ha iniziato l'abbinamento");
    let mut host = PairableHost::new(RpPairingSocket::new_device(stream), info);
    let accepted = host.accept(&mut file, |pin| async move { log(&format!("codice, se richiesto: {pin}")) });
    match timeout(EXCHANGE, accepted).await {
        Ok(Ok(peer)) => {
            log(&format!("abbinato con {} ({})", peer.name, peer.model));
            Ok(file.to_bytes())
        }
        Ok(Err(e)) => Err(format!("abbinamento: {e:?}")),
        Err(_) => Err("abbinamento: nessuna risposta".into()),
    }
}

/// A connection from the phone to itself has the same address at both ends.
fn is_this_device(stream: &TcpStream) -> bool {
    matches!((stream.peer_addr(), stream.local_addr()), (Ok(peer), Ok(local)) if peer.ip() == local.ip())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::{CStr, CString},
        io::Write,
        ptr::null_mut,
        sync::MutexGuard,
        time::Instant,
    };

    /// The pairing state is global, so the tests take turns.
    fn turn() -> MutexGuard<'static, ()> {
        static TURN: Mutex<()> = Mutex::new(());
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start() -> (String, String, u16) {
        let name = CString::new("Indietro").unwrap();
        let (mut id, mut records, mut port, mut error) = (null_mut(), null_mut(), 0, null_mut());
        assert_eq!(unsafe { in_pair_prepare(name.as_ptr(), &mut id, &mut records, &mut port, &mut error) }, 0);
        let text = |p| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string();
        (text(id), text(records), port)
    }

    fn accept_to(path: &str) -> (i32, String) {
        let path = CString::new(path).unwrap();
        let mut error = null_mut();
        let code = unsafe { in_pair_accept(path.as_ptr(), &mut error) };
        (code, if error.is_null() { String::new() } else { unsafe { CStr::from_ptr(error) }.to_str().unwrap().into() })
    }

    #[test]
    fn advertises_what_ios_looks_for() {
        let _turn = turn();
        let (id, records, port) = start();
        assert!(port != 0);
        assert!(id.len() <= 63, "limit of a Bonjour name");
        for expected in ["name\tIndietro".to_string(), format!("identifier\t{id}"), format!("model\t{MODEL}")] {
            assert!(records.lines().any(|l| l == expected), "{expected}");
        }
        assert!(records.lines().any(|l| l.starts_with("authTag\t") && l.len() > 10));
        in_pair_cancel();
    }

    #[test]
    fn cancelling_ends_the_wait() {
        let _turn = turn();
        start();
        let started = Instant::now();
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            in_pair_cancel();
        });
        let (code, error) = accept_to("/dev/null");
        assert_eq!((code, error.as_str()), (1, "abbinamento annullato"));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(accept_to("/dev/null").0, 1, "nothing left to accept");
    }

    #[test]
    fn a_broken_connection_writes_no_file() {
        let _turn = turn();
        let (_, _, port) = start();
        std::thread::spawn(move || {
            std::net::TcpStream::connect(("127.0.0.1", port)).unwrap().write_all(b"hello, not rppairing").unwrap();
        });
        let path = std::env::temp_dir().join("indietro-test-pairing.plist");
        let (code, error) = accept_to(path.to_str().unwrap());
        assert_eq!(code, 1);
        assert!(error.starts_with("abbinamento: "), "{error}");
        assert!(!path.exists());
    }
}
