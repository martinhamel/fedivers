use super::common::*;

pub(super) fn relative_time(iso: &str) -> String {
    if iso.is_empty() {
        return String::new();
    }
    let date = js_sys::Date::new(&JsValue::from_str(iso));
    let timestamp = date.get_time();
    if timestamp.is_nan() {
        return iso.to_string();
    }
    let now = NOW_TICK.with(|slot| {
        slot.borrow()
            .as_ref()
            .copied()
            .map(|signal| signal.get() as f64)
            .unwrap_or_else(js_sys::Date::now)
    });
    let seconds = ((now - timestamp) / 1000.0).max(0.0);
    if seconds < 60.0 {
        "à l’instant".to_string()
    } else if seconds < 3600.0 {
        format!("il y a {} min", (seconds / 60.0) as u64)
    } else if seconds < 86_400.0 {
        format!("il y a {} h", (seconds / 3600.0) as u64)
    } else if seconds < 604_800.0 {
        format!("il y a {} j", (seconds / 86_400.0) as u64)
    } else {
        format!(
            "{:02}/{:02}/{}",
            date.get_date(),
            date.get_month() + 1,
            date.get_full_year()
        )
    }
}

#[component]
pub(super) fn RelativeTime(iso: String) -> impl IntoView {
    view! { <time>{move || relative_time(&iso)}</time> }
}

