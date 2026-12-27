//! Where this computer is, as its operating system tells it: Windows' location service
//! (Windows.Devices.Geolocation), Core Location on macOS, GeoClue on Linux. Asked only when the
//! weather is asked for with no place named (weather.rs), never in the background. The system's
//! own permission question and setting decide: turned off, refused or not answered in time, there
//! is no location, and the weather falls back to the internet connection's approximate city
//! (Projord's server, worker/weather.js).
//!
//! The position is rounded to two decimals (about a kilometre) before anything else sees it, and
//! kept in memory only, for [`KEEP`], so asking twice in a row asks the system once.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a position is reused.
const KEEP: Duration = Duration::from_secs(10 * 60);
/// How long the system gets to answer (the permission question waits longer: [`ASK_WAIT`]).
#[cfg_attr(all(unix, not(target_os = "macos")), allow(dead_code))]
const WAIT: Duration = Duration::from_secs(5);
/// How long the system's permission question gets, the first time.
#[cfg_attr(windows, allow(dead_code))]
const ASK_WAIT: Duration = Duration::from_secs(30);

/// A position, rounded to about a kilometre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Here {
    pub lat: f64,
    pub lon: f64,
}

static LAST: Mutex<Option<(Instant, Option<Here>)>> = Mutex::new(None);

/// Where this computer is, if its system says and allows it.
pub fn here() -> Option<Here> {
    if cfg!(test) {
        return None;
    }
    if let Some((at, h)) = LAST.lock().ok().and_then(|l| *l) {
        if at.elapsed() < KEEP {
            return h;
        }
    }
    let t = Instant::now();
    let h = from_system().and_then(|(lat, lon)| rounded(lat, lon));
    crate::logs::append(
        "weather",
        &format!("this computer's location {} in {} ms", if h.is_some() { "given" } else { "not given" }, t.elapsed().as_millis()),
    );
    if let Ok(mut l) = LAST.lock() {
        *l = Some((Instant::now(), h));
    }
    h
}

/// A position rounded to two decimals; None when it isn't one.
fn rounded(lat: f64, lon: f64) -> Option<Here> {
    let r = |v: f64| (v * 100.0).round() / 100.0;
    let ok = lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0 && !(lat == 0.0 && lon == 0.0);
    ok.then(|| Here { lat: r(lat), lon: r(lon) })
}

#[cfg(windows)]
fn from_system() -> Option<(f64, f64)> {
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator};
    use windows::Foundation::TimeSpan;
    // Windows asks the person the first time (Settings > Privacy & security > Location decides
    // after that). Denied or switched off: no location.
    match Geolocator::RequestAccessAsync().and_then(|a| a.join()) {
        Ok(GeolocationAccessStatus::Allowed) => {}
        Ok(_) => return None,
        // Some Windows versions answer this only to packaged apps: the position request below
        // still follows the person's setting.
        Err(_) => {}
    }
    let g = Geolocator::new().ok()?;
    // A position up to ten minutes old is close enough for the weather.
    let pos = g.GetGeopositionAsyncWithAgeAndTimeout(TimeSpan::from(KEEP), TimeSpan::from(WAIT)).ok()?.join().ok()?;
    let p = pos.Coordinate().ok()?.Point().ok()?.Position().ok()?;
    Some((p.Latitude, p.Longitude))
}

#[cfg(target_os = "macos")]
fn from_system() -> Option<(f64, f64)> {
    mac::locate()
}

#[cfg(target_os = "macos")]
mod mac {
    //! Core Location: a CLLocationManager on the main thread, its delegate reporting the one
    //! position asked for (requestLocation), or that there's none.
    use super::{ASK_WAIT, WAIT};
    use objc2::encode::{Encode, Encoding};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol};
    use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
    use std::cell::RefCell;
    use std::sync::mpsc;
    use std::sync::Mutex;

    #[link(name = "CoreLocation", kind = "framework")]
    extern "C" {}

    /// CLLocationCoordinate2D.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Coordinate {
        latitude: f64,
        longitude: f64,
    }

    // SAFETY: the same layout and encoding as Core Location's CLLocationCoordinate2D.
    unsafe impl Encode for Coordinate {
        const ENCODING: Encoding = Encoding::Struct("CLLocationCoordinate2D", &[Encoding::Double, Encoding::Double]);
    }

    /// kCLAuthorizationStatus: not determined, restricted, denied, authorized (always), when in use.
    const NOT_DETERMINED: i32 = 0;
    const RESTRICTED: i32 = 1;
    const DENIED: i32 = 2;
    /// kCLLocationAccuracyKilometer.
    const KILOMETRE: f64 = 1000.0;

    /// Where the delegate sends the answer for the request waiting on it.
    static ANSWER: Mutex<Option<mpsc::Sender<Option<(f64, f64)>>>> = Mutex::new(None);

    fn answer(a: Option<(f64, f64)>) {
        if let Some(tx) = ANSWER.lock().ok().and_then(|mut t| t.take()) {
            let _ = tx.send(a);
        }
    }

    define_class!(
        // SAFETY: NSObject has no subclassing rules, and Delegate has no Drop.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "PanoramLocationDelegate"]
        struct Delegate;

        impl Delegate {
            #[unsafe(method(locationManager:didUpdateLocations:))]
            fn updated(&self, _manager: &AnyObject, locations: &AnyObject) {
                let last: Option<Retained<AnyObject>> = unsafe { msg_send![locations, lastObject] };
                answer(last.map(|l| {
                    let c: Coordinate = unsafe { msg_send![&*l, coordinate] };
                    (c.latitude, c.longitude)
                }));
            }

            #[unsafe(method(locationManager:didFailWithError:))]
            fn failed(&self, _manager: &AnyObject, _error: &AnyObject) {
                answer(None);
            }

            #[unsafe(method(locationManagerDidChangeAuthorization:))]
            fn authorization(&self, manager: &AnyObject) {
                // Called when the manager is made and after the person answers the question.
                act(manager);
            }
        }

        unsafe impl NSObjectProtocol for Delegate {}
    );

    /// Asks the person (the first time), says there's no position (refused), or asks for it.
    fn act(manager: &AnyObject) {
        let status: i32 = unsafe { msg_send![manager, authorizationStatus] };
        match status {
            NOT_DETERMINED => {
                let _: () = unsafe { msg_send![manager, requestWhenInUseAuthorization] };
            }
            RESTRICTED | DENIED => answer(None),
            _ => {
                let _: () = unsafe { msg_send![manager, requestLocation] };
            }
        }
    }

    impl Delegate {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            unsafe { msg_send![Self::alloc(mtm), init] }
        }
    }

    thread_local! {
        /// The manager and its delegate, kept on the main thread while a request is open.
        static MANAGER: RefCell<Option<(Retained<AnyObject>, Retained<Delegate>)>> = const { RefCell::new(None) };
    }

    pub fn locate() -> Option<(f64, f64)> {
        let (tx, rx) = mpsc::channel();
        *ANSWER.lock().ok()? = Some(tx);
        dispatch2::DispatchQueue::main().exec_async(|| {
            let Some(mtm) = MainThreadMarker::new() else { return answer(None) };
            let Some(class) = AnyClass::get(c"CLLocationManager") else { return answer(None) };
            let manager: Retained<AnyObject> = unsafe { msg_send![class, new] };
            let delegate = Delegate::new(mtm);
            unsafe {
                let _: () = msg_send![&*manager, setDesiredAccuracy: KILOMETRE];
                let _: () = msg_send![&*manager, setDelegate: &*delegate];
            }
            // Core Location also reports the authorization to the delegate (which acts the same
            // way); a second request is harmless, the first answer is the one kept.
            act(&manager);
            MANAGER.with(|m| *m.borrow_mut() = Some((manager, delegate)));
        });
        // The first time, the person answers the system's question before the position comes.
        let got = rx.recv_timeout(ASK_WAIT.max(WAIT)).ok().flatten();
        if let Ok(mut a) = ANSWER.lock() {
            a.take();
        }
        dispatch2::DispatchQueue::main().exec_async(|| {
            MANAGER.with(|m| {
                if let Some((manager, _)) = m.borrow_mut().take() {
                    unsafe {
                        let none: Option<&AnyObject> = None;
                        let _: () = msg_send![&*manager, setDelegate: none];
                    }
                }
            });
        });
        got
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn from_system() -> Option<(f64, f64)> {
    // GeoClue answers on the system bus; its agent (the desktop's) asks the person if it's set to.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("location".into())
        .spawn(move || {
            let _ = tx.send(geoclue());
        })
        .ok()?;
    rx.recv_timeout(ASK_WAIT).ok().flatten()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn geoclue() -> Option<(f64, f64)> {
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::OwnedObjectPath;
    const BUS: &str = "org.freedesktop.GeoClue2";
    let conn = Connection::system().ok()?;
    let manager = Proxy::new(&conn, BUS, "/org/freedesktop/GeoClue2/Manager", "org.freedesktop.GeoClue2.Manager").ok()?;
    let path: OwnedObjectPath = manager.call("GetClient", &()).ok()?;
    let client = Proxy::new(&conn, BUS, path.as_str(), "org.freedesktop.GeoClue2.Client").ok()?;
    // Who's asking (panoram.desktop), and the city level is enough (GCLUE_ACCURACY_LEVEL_CITY).
    client.set_property("DesktopId", "panoram").ok()?;
    client.set_property("RequestedAccuracyLevel", 4u32).ok()?;
    let mut updates = client.receive_signal("LocationUpdated").ok()?;
    let _: () = client.call("Start", &()).ok()?;
    let found = updates.next().and_then(|m| m.body().deserialize::<(OwnedObjectPath, OwnedObjectPath)>().ok()).and_then(|(_, new)| {
        let at = Proxy::new(&conn, BUS, new.as_str(), "org.freedesktop.GeoClue2.Location").ok()?;
        Some((at.get_property::<f64>("Latitude").ok()?, at.get_property::<f64>("Longitude").ok()?))
    });
    let _: zbus::Result<()> = client.call("Stop", &());
    found
}

#[cfg(not(any(windows, unix)))]
fn from_system() -> Option<(f64, f64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_to_about_a_kilometre() {
        assert_eq!(rounded(44.024_83, -88.542_61), Some(Here { lat: 44.02, lon: -88.54 }));
        assert_eq!(rounded(0.0, 0.0), None, "no fix reads as 0, 0");
        assert_eq!(rounded(f64::NAN, 1.0), None);
        assert_eq!(rounded(91.0, 1.0), None);
    }

    #[test]
    fn tests_never_ask_the_system() {
        assert_eq!(here(), None);
    }
}
