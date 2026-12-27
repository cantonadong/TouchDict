//! Draws page states without a window: `pages <states.json> <output dir>`.
//! Each state: {"name", "page": "main|popup|settings", "w", "h", "data", "input"?}. Writes PPM pictures and wanted heights.
#[allow(dead_code)]
#[path = "../src/ui/mod.rs"]
mod ui;
#[path = "../src/dates.rs"]
mod dates;
mod diagnostics {
    pub fn record(message: &str) {
        eprintln!("{message}");
    }
}
use ui::{Kind, gfx::Gfx, view::View};

fn main() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    let args: Vec<String> = std::env::args().collect();
    let states: serde_json::Value = serde_json::from_slice(&std::fs::read(&args[1]).unwrap()).unwrap();
    let gfx = Gfx::new().unwrap();
    for state in states.as_array().unwrap() {
        let kind = match state["page"].as_str().unwrap() {
            "main" => Kind::Main,
            "popup" => Kind::Popup,
            _ => Kind::Settings,
        };
        let (w, h) = (state["w"].as_i64().unwrap() as i32, state["h"].as_i64().unwrap() as i32);
        let mut view = View::new(kind, gfx.clone());
        view.plain_input = true;
        view.apply(state["data"].clone());
        if state["menu"] == true {
            view.hover = Some(ui::view::Id::Export);
        }
        let surface = gfx.surface(w, h).unwrap();
        surface.draw(&gfx, |p| view.draw(p, w as f32, h as f32)).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..20 {
            surface.draw(&gfx, |p| view.draw(p, w as f32, h as f32)).unwrap();
        }
        let name = state["name"].as_str().unwrap();
        println!("{name}: height {} draw {:.1} ms", view.height, start.elapsed().as_secs_f64() * 50.0);
        let mut file = format!("P6 {w} {h} 255\n").into_bytes();
        file.extend(surface.rgb().unwrap());
        std::fs::write(format!("{}/{name}.ppm", args[2]), file).unwrap();
    }
}
