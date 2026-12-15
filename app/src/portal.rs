// SPDX-License-Identifier: GPL-2.0-or-later
//! XDG desktop portal calls: colour picker (eyedropper) and ScreenCast.
//! Works on Wayland and X11 wherever xdg-desktop-portal is running.

use std::collections::HashMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::process::{Child, Command, Stdio};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const DEST: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";

fn token() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    format!("umbrella{}_{n}", std::process::id())
}

/// Call a portal method that answers through a Request object, and wait for
/// the Response signal. `body` must take the handle token at `options`.
fn request<B>(conn: &Connection, iface: &str, method: &str, build: impl FnOnce(&str) -> B) -> Result<HashMap<String, OwnedValue>, String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let tok = token();
    let sender = conn.unique_name().ok_or("no D-Bus name")?.trim_start_matches(':').replace('.', "_");
    let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{tok}");
    // Subscribe before calling, so the reply cannot be missed.
    let req = Proxy::new(conn, DEST, req_path.as_str(), "org.freedesktop.portal.Request").map_err(|e| e.to_string())?;
    let mut signals = req.receive_signal("Response").map_err(|e| e.to_string())?;
    let p = Proxy::new(conn, DEST, PATH, iface).map_err(|e| e.to_string())?;
    let _: OwnedObjectPath = p.call(method, &build(&tok)).map_err(|e| e.to_string())?;
    let msg = signals.next().ok_or("portal closed the request")?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().map_err(|e| e.to_string())?;
    match code {
        0 => Ok(results),
        1 => Err("cancelled".into()),
        _ => Err("the portal refused".into()),
    }
}

fn opts(tok: &str) -> HashMap<&'static str, Value<'static>> {
    let mut m = HashMap::new();
    m.insert("handle_token", Value::from(tok.to_string()));
    m
}

/// Eyedropper: let the user click anywhere on screen and return that colour.
pub fn pick_color() -> Result<umbrella_core::Rgb, String> {
    let conn = Connection::session().map_err(|e| e.to_string())?;
    let r = request(&conn, "org.freedesktop.portal.Screenshot", "PickColor", |t| ("", opts(t)))?;
    let v = r.get("color").ok_or("no colour returned")?;
    let (red, green, blue): (f64, f64, f64) =
        v.try_clone().map_err(|e| e.to_string())?.try_into().map_err(|e: zbus::zvariant::Error| e.to_string())?;
    let c = |f: f64| (f.clamp(0.0, 1.0) * 255.0).round() as u8;
    Ok(umbrella_core::Rgb::new(c(red), c(green), c(blue)))
}

/// Ask for a screen to share. Returns the PipeWire remote fd and node id.
pub fn start_screencast() -> Result<(OwnedFd, u32), String> {
    let conn = Connection::session().map_err(|e| e.to_string())?;
    let sc = "org.freedesktop.portal.ScreenCast";
    let r = request(&conn, sc, "CreateSession", |t| {
        let mut o = opts(t);
        o.insert("session_handle_token", Value::from(format!("{t}s")));
        (o,)
    })?;
    let session: String =
        r.get("session_handle").and_then(|v| v.try_clone().ok()).and_then(|v| String::try_from(v).ok()).ok_or("no session")?;
    let session_path = zbus::zvariant::ObjectPath::try_from(session.as_str()).map_err(|e| e.to_string())?;
    request(&conn, sc, "SelectSources", |t| {
        let mut o = opts(t);
        o.insert("types", Value::from(1u32)); // monitor
        o.insert("multiple", Value::from(false));
        (session_path.clone(), o)
    })?;
    let r = request(&conn, sc, "Start", |t| (session_path.clone(), "", opts(t)))?;
    let streams = r.get("streams").ok_or("no stream")?;
    let streams: Vec<(u32, HashMap<String, OwnedValue>)> =
        streams.try_clone().map_err(|e| e.to_string())?.try_into().map_err(|e: zbus::zvariant::Error| e.to_string())?;
    let node = streams.first().map(|s| s.0).ok_or("no stream")?;
    let p = Proxy::new(&conn, DEST, PATH, sc).map_err(|e| e.to_string())?;
    let empty: HashMap<&str, Value> = HashMap::new();
    let fd: zbus::zvariant::OwnedFd = p.call("OpenPipeWireRemote", &(session_path, empty)).map_err(|e| e.to_string())?;
    // Keep the session alive for as long as the process runs.
    std::mem::forget(conn);
    Ok((fd.into(), node))
}

/// Read 16×9 RGB frames from the PipeWire stream through GStreamer.
pub fn spawn_frame_reader(fd: OwnedFd, node: u32) -> std::io::Result<Child> {
    use std::os::unix::process::CommandExt;
    let raw = fd.as_raw_fd();
    let mut cmd = Command::new("gst-launch-1.0");
    cmd.args([
        "-q",
        "pipewiresrc",
        "fd=3",
        &format!("path={node}"),
        // Copy frames into normal memory: DMA-BUF frames often fail to convert.
        "always-copy=true",
        "!",
        "videoconvert",
        "!",
        "videoscale",
        "!",
        // No fixed frame rate: screen streams are often variable-rate, and
        // fixing it without videorate fails caps negotiation.
        "video/x-raw,format=RGB,width=16,height=9",
        "!",
        "fdsink",
        "fd=1",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    // SAFETY: dup2 is async-signal-safe; runs in the child before exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(raw, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn();
    drop(fd);
    child
}
