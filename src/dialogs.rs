//! What pages ask people, in the system's own dialogs, menus and pickers.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::script::Asker;

/// The most files a folder that is chosen gives a page.
const MOST_FILES: usize = 1000;

thread_local! {
    static CURRENT: RefCell<Option<Rc<Dialogs>>> = const { RefCell::new(None) };
    static STAND_IN: RefCell<Option<Rc<dyn Asker>>> = const { RefCell::new(None) };
}

/// Answers for the pages opened on this thread from now on, where no person is there to.
pub fn stand_in(asker: Rc<dyn Asker>) {
    STAND_IN.with(|stand_in| *stand_in.borrow_mut() = Some(asker));
}

/// Asks for the pages of the window.
#[derive(Debug, Default)]
pub struct Dialogs {
    /// The page people look at.
    shown: Cell<u64>,
}

impl Dialogs {
    /// Starts asking for the pages opened on this thread from now on.
    pub fn start() -> Rc<Self> {
        let dialogs = Rc::new(Self::default());
        CURRENT.with(|current| *current.borrow_mut() = Some(Rc::clone(&dialogs)));
        dialogs
    }

    /// Notes the page people look at, which alone may ask.
    pub fn show(&self, page: Option<u64>) {
        self.shown.set(page.unwrap_or(0));
    }
}

/// What asks for pages that are opened now, if anything does.
pub fn asker() -> Option<Rc<dyn Asker>> {
    if let Some(stand_in) = STAND_IN.with(|stand_in| stand_in.borrow().clone()) {
        return Some(stand_in);
    }
    let current = CURRENT.with(|current| current.borrow().clone());
    current.map(|dialogs| dialogs as Rc<dyn Asker>)
}

/// The endings of file names that the types a page accepts stand for. Nothing means any.
fn endings(accept: &[String]) -> Vec<String> {
    let mut endings = Vec::new();
    for kind in accept.iter().map(|kind| kind.trim().to_ascii_lowercase()) {
        let more: &[&str] = match kind.as_str() {
            "" => continue,
            "image/*" => &[
                "png", "jpg", "jpeg", "gif", "webp", "heic", "svg", "bmp", "tiff",
            ],
            "audio/*" => &["mp3", "m4a", "wav", "aac", "ogg", "flac", "webm"],
            "video/*" => &["mp4", "mov", "webm", "m4v"],
            "text/*" => &[
                "txt", "md", "markdown", "csv", "html", "json", "yaml", "yml",
            ],
            "application/pdf" => &["pdf"],
            "text/plain" => &["txt"],
            "text/csv" => &["csv"],
            "text/markdown" => &["md", "markdown"],
            "application/json" => &["json"],
            "image/png" => &["png"],
            "image/jpeg" => &["jpg", "jpeg"],
            _ => match kind.strip_prefix('.') {
                Some(ending) => {
                    endings.push(ending.to_owned());
                    continue;
                }
                // A type that is not known here could be anything.
                None => return Vec::new(),
            },
        };
        endings.extend(more.iter().map(|ending| (*ending).to_owned()));
    }
    endings
}

/// The files in a folder and those in it, as far as there are not too many.
fn files_in(folder: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        if out.len() >= MOST_FILES {
            return;
        }
        let hidden = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with('.'));
        if hidden || path.is_symlink() {
            continue;
        }
        if path.is_dir() {
            files_in(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Days since 1970 as year, month and day.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted + 2) / 5 + 1) as u32;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    } as u32;
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

/// Year, month and day as days since 1970.
fn days(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The moment the value of a field stands for, in seconds since 1970, as if it were in UTC.
fn moment(kind: &str, value: &str) -> Option<f64> {
    let numbers: Vec<i64> = value
        .split(['-', 'T', ':', 'W'])
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    let at = |year: i64, month: i64, day: i64, hour: i64, minute: i64| {
        let valid = (1..=12).contains(&month) && (1..=31).contains(&day);
        let day = days(year, month as u32, day as u32);
        valid.then_some((day * 86_400 + hour * 3600 + minute * 60) as f64)
    };
    match (kind, &numbers[..]) {
        ("date", [year, month, day]) => at(*year, *month, *day, 12, 0),
        ("datetime-local", [year, month, day, hour, minute, ..]) => {
            at(*year, *month, *day, *hour, *minute)
        }
        ("time", [hour, minute, ..]) => at(2000, 1, 1, *hour, *minute),
        ("month", [year, month]) => at(*year, *month, 1, 12, 0),
        ("week", [year, week]) => {
            at(*year, 1, 4, 12, 0).map(|start| start + (week - 1) as f64 * 604_800.0)
        }
        _ => None,
    }
}

/// The value of a field for a moment.
fn value_of(kind: &str, seconds: f64) -> String {
    let seconds = seconds.floor() as i64;
    let (year, month, day) = civil(seconds.div_euclid(86_400));
    let minutes = seconds.rem_euclid(86_400) / 60;
    let (hour, minute) = (minutes / 60, minutes % 60);
    match kind {
        "datetime-local" => format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}"),
        "time" => format!("{hour:02}:{minute:02}"),
        "month" => format!("{year:04}-{month:02}"),
        "week" => {
            let day_of_year = seconds.div_euclid(86_400) - days(year, 1, 1);
            format!("{year:04}-W{:02}", day_of_year / 7 + 1)
        }
        _ => format!("{year:04}-{month:02}-{day:02}"),
    }
}

/// A colour as `#rrggbb`, from one written so.
fn rgb(value: &str) -> (f64, f64, f64) {
    let hex = value.trim().trim_start_matches('#');
    let part = |at: usize| {
        let byte = hex
            .get(at..at + 2)
            .and_then(|part| u8::from_str_radix(part, 16).ok());
        f64::from(byte.unwrap_or(0)) / 255.0
    };
    (part(0), part(2), part(4))
}

#[cfg(target_os = "macos")]
mod system {
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSAlert, NSAlertFirstButtonReturn, NSApplication, NSColor, NSColorSpace, NSColorWell,
        NSDatePicker, NSDatePickerElementFlags, NSDatePickerStyle, NSEvent, NSMenu, NSMenuItem,
        NSModalResponseOK, NSOpenPanel, NSTextField, NSView,
    };
    use objc2_foundation::{NSArray, NSDate, NSPoint, NSRect, NSSize, NSString, NSTimeZone};

    /// Shows a dialog with buttons and maybe something more in it. Returns the button pressed.
    pub fn alert(
        title: &str,
        text: &str,
        buttons: &[&str],
        more: Option<&NSView>,
    ) -> Option<usize> {
        let mtm = MainThreadMarker::new()?;
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(text));
        for button in buttons {
            alert.addButtonWithTitle(&NSString::from_str(button));
        }
        alert.setAccessoryView(more);
        NSApplication::sharedApplication(mtm).activate();
        let pressed = alert.runModal() - NSAlertFirstButtonReturn;
        usize::try_from(pressed).ok()
    }

    pub fn prompt(title: &str, text: &str, default: &str) -> Option<String> {
        let mtm = MainThreadMarker::new()?;
        let size = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(280.0, 24.0));
        let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), size);
        field.setStringValue(&NSString::from_str(default));
        let pressed = alert(title, text, &["OK", "Cancel"], Some(&field))?;
        (pressed == 0).then(|| field.stringValue().to_string())
    }

    pub fn files(endings: &[String], many: bool, folder: bool) -> Vec<std::path::PathBuf> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Vec::new();
        };
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseFiles(!folder);
        panel.setCanChooseDirectories(folder);
        panel.setAllowsMultipleSelection(many);
        if !endings.is_empty() {
            let endings: Vec<Retained<NSString>> = endings
                .iter()
                .map(|ending| NSString::from_str(ending))
                .collect();
            // What replaces it takes another crate, for type identifiers.
            #[allow(deprecated, reason = "the endings of names are what pages give")]
            panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&endings)));
        }
        NSApplication::sharedApplication(mtm).activate();
        if panel.runModal() != NSModalResponseOK {
            return Vec::new();
        }
        let urls = panel.URLs();
        let paths = (0..urls.count()).filter_map(|at| urls.objectAtIndex(at).path());
        paths
            .map(|path| std::path::PathBuf::from(path.to_string()))
            .collect()
    }

    pub fn choose(entries: &[(String, bool)], current: Option<usize>) -> Option<usize> {
        let mtm = MainThreadMarker::new()?;
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let mut chosen = None;
        for (index, (label, usable)) in entries.iter().enumerate() {
            let item = NSMenuItem::new(mtm);
            item.setTitle(&NSString::from_str(label));
            item.setEnabled(*usable);
            item.setTag(index as isize);
            if Some(index) == current {
                item.setState(1);
                chosen = Some(Retained::clone(&item));
            }
            menu.addItem(&item);
        }
        let at = NSEvent::mouseLocation();
        let picked = menu.popUpMenuPositioningItem_atLocation_inView(chosen.as_deref(), at, None);
        let item = menu.highlightedItem().filter(|_| picked)?;
        usize::try_from(item.tag()).ok()
    }

    pub fn date(title: &str, kind: &str, seconds: f64) -> Option<f64> {
        let mtm = MainThreadMarker::new()?;
        let picker = NSDatePicker::new(mtm);
        picker.setDatePickerStyle(NSDatePickerStyle::ClockAndCalendar);
        let elements = match kind {
            "time" => NSDatePickerElementFlags::HourMinute,
            "datetime-local" => {
                NSDatePickerElementFlags::YearMonthDay | NSDatePickerElementFlags::HourMinute
            }
            _ => NSDatePickerElementFlags::YearMonthDay,
        };
        picker.setDatePickerElements(elements);
        // Values are written as they are, without a place on earth.
        picker.setTimeZone(Some(&NSTimeZone::timeZoneForSecondsFromGMT(0)));
        picker.setDateValue(&NSDate::dateWithTimeIntervalSince1970(seconds));
        picker.sizeToFit();
        let pressed = alert(title, "", &["OK", "Cancel"], Some(&picker))?;
        (pressed == 0).then(|| picker.dateValue().timeIntervalSince1970())
    }

    pub fn color(title: &str, (r, g, b): (f64, f64, f64)) -> Option<(f64, f64, f64)> {
        let mtm = MainThreadMarker::new()?;
        let well = NSColorWell::new(mtm);
        well.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(120.0, 32.0),
        ));
        well.setColor(&NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0));
        let pressed = alert(title, "", &["OK", "Cancel"], Some(&well))?;
        let color = well
            .color()
            .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
        (pressed == 0).then(|| {
            (
                color.redComponent(),
                color.greenComponent(),
                color.blueComponent(),
            )
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    pub fn alert(_: &str, _: &str, _: &[&str], _: Option<&()>) -> Option<usize> {
        None
    }

    pub fn prompt(_: &str, _: &str, _: &str) -> Option<String> {
        None
    }

    pub fn files(_: &[String], _: bool, _: bool) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    pub fn choose(_: &[(String, bool)], _: Option<usize>) -> Option<usize> {
        None
    }

    pub fn date(_: &str, _: &str, _: f64) -> Option<f64> {
        None
    }

    pub fn color(_: &str, _: (f64, f64, f64)) -> Option<(f64, f64, f64)> {
        None
    }
}

impl Asker for Dialogs {
    fn shows(&self, page: u64) -> bool {
        self.shown.get() == page
    }

    fn alert(&self, site: &str, text: &str) {
        system::alert(&format!("{site} says"), text, &["OK"], None);
    }

    fn confirm(&self, site: &str, text: &str) -> bool {
        system::alert(&format!("{site} says"), text, &["OK", "Cancel"], None) == Some(0)
    }

    fn prompt(&self, site: &str, text: &str, default: &str) -> Option<String> {
        system::prompt(&format!("{site} says"), text, default)
    }

    fn files(&self, accept: &[String], many: bool, folder: bool) -> Vec<PathBuf> {
        let chosen = system::files(&endings(accept), many, folder);
        if !folder {
            return chosen;
        }
        let mut files = Vec::new();
        for folder in chosen {
            files_in(&folder, &mut files);
        }
        files
    }

    fn choose(&self, entries: &[(String, bool)], current: Option<usize>) -> Option<usize> {
        system::choose(entries, current)
    }

    fn date(&self, kind: &str, value: &str) -> Option<String> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.map_or(0.0, |since| since.as_secs_f64());
        let start = moment(kind, value).unwrap_or(now);
        let title = match kind {
            "time" => "Choose a time",
            _ => "Choose a date",
        };
        let chosen = system::date(title, kind, start)?;
        Some(value_of(kind, chosen))
    }

    fn color(&self, value: &str) -> Option<String> {
        let (r, g, b) = system::color("Choose a colour", rgb(value))?;
        let byte = |part: f64| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
        Some(format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_there_and_back() {
        for (kind, value) in [
            ("date", "2026-11-25"),
            ("date", "1999-02-28"),
            ("datetime-local", "2024-02-29T23:59"),
            ("time", "07:05"),
            ("month", "2026-01"),
        ] {
            let seconds = moment(kind, value).unwrap_or_default();
            assert_eq!(value_of(kind, seconds), value, "{kind}");
        }
        assert_eq!(moment("date", "2026-13-01"), None);
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(days(2000, 3, 1), 11_017);
    }

    #[test]
    fn types_become_endings() {
        let accept =
            |list: &[&str]| endings(&list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert_eq!(accept(&["application/pdf", ".DOCX"]), ["pdf", "docx"]);
        assert!(accept(&["image/*"]).contains(&"png".to_owned()));
        assert!(accept(&["application/x-unknown", ".pdf"]).is_empty());
        assert!(accept(&[""]).is_empty());
        assert_eq!(rgb("#ff8000"), (1.0, 128.0 / 255.0, 0.0));
    }
}
