use super::common::*;
use super::storage::*;

pub(super) const LANGUAGES: &[(&str, &str)] = &[
    ("fr", "Français"),
    ("en", "English"),
    ("es", "Español"),
    ("de", "Deutsch"),
    ("it", "Italiano"),
    ("pt", "Português"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("ja", "日本語"),
    ("zh", "中文"),
    ("ar", "العربية"),
    ("ca", "Català"),
    ("sv", "Svenska"),
    ("no", "Norsk"),
    ("da", "Dansk"),
    ("fi", "Suomi"),
    ("cs", "Čeština"),
    ("el", "Ελληνικά"),
    ("tr", "Türkçe"),
    ("he", "עברית"),
    ("hi", "हिन्दी"),
    ("ko", "한국어"),
    ("vi", "Tiếng Việt"),
    ("id", "Bahasa Indonesia"),
    ("ro", "Română"),
    ("hu", "Magyar"),
    ("fa", "فارسی"),
];

pub(super) fn language_label(code: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(candidate, _)| *candidate == code)
        .map(|(_, label)| *label)
        .unwrap_or("Français")
}

pub(super) fn supported_language(raw: &str) -> Option<&'static str> {
    let primary = raw
        .trim()
        .to_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_string();
    LANGUAGES
        .iter()
        .find(|(code, _)| *code == primary)
        .map(|(code, _)| *code)
}

/// Langue par défaut de l'utilisateur : préférence enregistrée ou langue du
/// navigateur, avec le français en dernier recours.
pub(super) fn preferred_language() -> String {
    if let Some(saved) = storage().and_then(|storage| storage.get_item("fedivers-language").ok().flatten()) {
        if let Some(code) = supported_language(&saved) {
            return code.to_string();
        }
    }
    if let Some(browser) = web_sys::window()
        .and_then(|window| window.navigator().language())
        .and_then(|language| supported_language(&language))
    {
        return browser.to_string();
    }
    "fr".to_string()
}

pub(super) fn persist_language(language: &str) {
    if let Some(storage) = storage() {
        let _ = storage.set_item("fedivers-language", language);
    }
}

pub(super) fn jpeg_exif_orientation(bytes: &[u8]) -> u8 {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return 1;
    }
    let mut index = 2usize;
    while index + 4 <= bytes.len() {
        if bytes[index] != 0xff {
            index += 1;
            continue;
        }
        let mut marker = bytes[index + 1];
        index += 2;
        while marker == 0xff && index < bytes.len() {
            marker = bytes[index];
            index += 1;
        }
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if index + 2 > bytes.len() {
            break;
        }
        let length = u16::from_be_bytes([bytes[index], bytes[index + 1]]) as usize;
        if length < 2 || index + length > bytes.len() {
            break;
        }
        let segment = &bytes[index + 2..index + length];
        if marker == 0xe1 && segment.len() > 6 && &segment[..6] == b"Exif\0\0" {
            let tiff = &segment[6..];
            if tiff.len() < 8 {
                break;
            }
            let little = &tiff[..2] == b"II";
            let big = &tiff[..2] == b"MM";
            if !little && !big {
                break;
            }
            let read16 = |offset: usize| -> Option<u16> {
                let slice = tiff.get(offset..offset + 2)?;
                Some(if little {
                    u16::from_le_bytes([slice[0], slice[1]])
                } else {
                    u16::from_be_bytes([slice[0], slice[1]])
                })
            };
            let read32 = |offset: usize| -> Option<u32> {
                let slice = tiff.get(offset..offset + 4)?;
                Some(if little {
                    u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
                } else {
                    u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])
                })
            };
            if read16(2) != Some(42) {
                break;
            }
            let Some(ifd_offset) = read32(4).map(|value| value as usize) else {
                break;
            };
            let Some(count) = read16(ifd_offset) else {
                break;
            };
            for entry in 0..count as usize {
                let offset = ifd_offset + 2 + entry * 12;
                if offset + 12 > tiff.len() {
                    break;
                }
                if read16(offset) == Some(0x0112) {
                    return read16(offset + 8).unwrap_or(1).clamp(1, 8) as u8;
                }
            }
            break;
        }
        index += length;
    }
    1
}

const MAX_IMAGE_DIMENSION: f64 = 4096.0;
const MAX_IMAGE_BYTES: f64 = 8.0 * 1024.0 * 1024.0;

pub(super) async fn normalize_image_orientation(
    bytes: Vec<u8>,
    content_type: String,
    orientation: u8,
) -> Option<(Vec<u8>, String, String)> {
    let script = r##"
        (async (bytes, type, orientation, maxDimension, maxBytes) => {
            try {
                const blob = new Blob([bytes], { type });
                const bitmap = await createImageBitmap(blob, { imageOrientation: "none" });
                const width = bitmap.width;
                const height = bitmap.height;
                const swap = orientation >= 5 && orientation <= 8;
                const logicalWidth = swap ? height : width;
                const logicalHeight = swap ? width : height;
                const maxDim = Math.max(logicalWidth, logicalHeight);
                if (orientation <= 1 && maxDim <= maxDimension && bytes.length <= maxBytes) {
                    return null;
                }
                let scale = Math.min(1, maxDimension / maxDim);
                let outType = (type === "image/png" || type === "image/webp") ? type : "image/jpeg";
                let quality = 0.92;
                let outBlob = null;
                for (let attempt = 0; attempt < 9; attempt++) {
                    const canvas = document.createElement("canvas");
                    canvas.width = Math.max(1, Math.round(logicalWidth * scale));
                    canvas.height = Math.max(1, Math.round(logicalHeight * scale));
                    const ctx = canvas.getContext("2d");
                    if (!ctx) return null;
                    if (outType === "image/jpeg") {
                        ctx.fillStyle = "#fff";
                        ctx.fillRect(0, 0, canvas.width, canvas.height);
                    }
                    ctx.save();
                    ctx.scale(scale, scale);
                    switch (orientation) {
                        case 2: ctx.transform(-1, 0, 0, 1, width, 0); break;
                        case 3: ctx.transform(-1, 0, 0, -1, width, height); break;
                        case 4: ctx.transform(1, 0, 0, -1, 0, height); break;
                        case 5: ctx.transform(0, 1, 1, 0, 0, 0); break;
                        case 6: ctx.transform(0, 1, -1, 0, height, 0); break;
                        case 7: ctx.transform(0, -1, -1, 0, height, width); break;
                        case 8: ctx.transform(0, -1, 1, 0, 0, width); break;
                    }
                    ctx.drawImage(bitmap, 0, 0);
                    ctx.restore();
                    if (outType === "image/png" && attempt >= 3) {
                        outType = "image/webp";
                    }
                    outBlob = await new Promise((resolve) => canvas.toBlob(resolve, outType, quality));
                    if (!outBlob) {
                        if (outType === "image/webp") {
                            outType = "image/png";
                            continue;
                        }
                        return null;
                    }
                    if (outBlob.size <= maxBytes) break;
                    if (outType === "image/jpeg" || outType === "image/webp") {
                        if (quality > 0.65) {
                            quality = Math.max(0.6, quality - 0.12);
                        } else {
                            scale *= 0.8;
                        }
                    } else {
                        scale *= 0.8;
                    }
                }
                if (!outBlob) return null;
                const buffer = await outBlob.arrayBuffer();
                return {
                    bytes: new Uint8Array(buffer),
                    type: outType,
                    previewUrl: URL.createObjectURL(outBlob),
                };
            } catch (_) {
                return null;
            }
        })
    "##;
    let function = js_sys::eval(script).ok()?;
    let function: js_sys::Function = function.dyn_into().ok()?;
    let array = js_sys::Uint8Array::from(bytes.as_slice());
    let promise = function
        .call5(
            &JsValue::UNDEFINED,
            &array,
            &JsValue::from_str(&content_type),
            &JsValue::from(orientation as u32),
            &JsValue::from_f64(MAX_IMAGE_DIMENSION),
            &JsValue::from_f64(MAX_IMAGE_BYTES),
        )
        .ok()?;
    let promise: js_sys::Promise = promise.dyn_into().ok()?;
    let result = JsFuture::from(promise).await.ok()?;
    if result.is_null() || result.is_undefined() {
        return None;
    }
    let bytes_value = js_sys::Reflect::get(&result, &JsValue::from_str("bytes")).ok()?;
    let array: js_sys::Uint8Array = bytes_value.dyn_into().ok()?;
    let type_value = js_sys::Reflect::get(&result, &JsValue::from_str("type")).ok()?;
    let type_text = type_value.as_string()?;
    let preview_value = js_sys::Reflect::get(&result, &JsValue::from_str("previewUrl")).ok()?;
    let preview = preview_value.as_string()?;
    Some((array.to_vec(), type_text, preview))
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ComposerAttachment {
    pub(super) bytes: Vec<u8>,
    pub(super) content_type: String,
    pub(super) preview: String,
    pub(super) alt: String,
}

pub(super) struct DecodedImage {
    bytes: Vec<u8>,
    content_type: String,
    preview: String,
}

pub(super) async fn decode_image_file(file: web_sys::File) -> Result<DecodedImage, String> {
    let content_type = file.type_();
    if !content_type.starts_with("image/") {
        return Err("Le fichier collé n’est pas une image.".to_string());
    }
    let raw_preview = web_sys::Url::create_object_url_with_blob(file.as_ref()).ok();
    let Ok(buffer) = JsFuture::from(file.array_buffer()).await else {
        return Err("Lecture de l’image impossible.".to_string());
    };
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    let orientation = jpeg_exif_orientation(&bytes);
    if let Some((normalized, normalized_type, preview)) =
        normalize_image_orientation(bytes.clone(), content_type.clone(), orientation).await
    {
        return Ok(DecodedImage {
            bytes: normalized,
            content_type: normalized_type,
            preview,
        });
    }
    Ok(DecodedImage {
        bytes,
        content_type,
        preview: raw_preview.unwrap_or_default(),
    })
}

pub(super) fn load_image_file(
    file: web_sys::File,
    set_bytes: WriteSignal<Option<Vec<u8>>>,
    set_type: WriteSignal<String>,
    set_preview: WriteSignal<Option<String>>,
    set_pending: WriteSignal<bool>,
    set_status: WriteSignal<String>,
) {
    let content_type = file.type_();
    if !content_type.starts_with("image/") {
        set_pending.set(false);
        set_status.set("Le fichier collé n’est pas une image.".to_string());
        return;
    }
    let preview = web_sys::Url::create_object_url_with_blob(file.as_ref()).ok();
    set_preview.set(preview);
    set_pending.set(true);
    set_status.set("Traitement de l’image…".to_string());
    spawn_local(async move {
        match decode_image_file(file).await {
            Ok(image) => {
                set_bytes.set(Some(image.bytes));
                set_type.set(image.content_type);
                if !image.preview.is_empty() {
                    set_preview.set(Some(image.preview));
                }
                set_pending.set(false);
                set_status.set(String::new());
            }
            Err(error) => {
                set_pending.set(false);
                set_status.set(error);
            }
        }
    });
}

pub(super) fn read_image(
    event: &web_sys::Event,
    set_bytes: WriteSignal<Option<Vec<u8>>>,
    set_type: WriteSignal<String>,
    set_preview: WriteSignal<Option<String>>,
    set_pending: WriteSignal<bool>,
    set_status: WriteSignal<String>,
) {
    let Some(input) = event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
    else {
        return;
    };
    let Some(file) = input.files().and_then(|files| files.get(0)) else {
        return;
    };
    load_image_file(file, set_bytes, set_type, set_preview, set_pending, set_status);
}

pub(super) fn add_composer_images(
    files: Vec<web_sys::File>,
    set_attachments: WriteSignal<Vec<ComposerAttachment>>,
    set_pending: WriteSignal<bool>,
    set_status: WriteSignal<String>,
) {
    if files.is_empty() {
        return;
    }
    set_pending.set(true);
    set_status.set("Lecture des images…".to_string());
    spawn_local(async move {
        let mut last_error = None;
        for file in files {
            match decode_image_file(file).await {
                Ok(image) => {
                    set_attachments.update(|items| {
                        items.push(ComposerAttachment {
                            bytes: image.bytes,
                            content_type: image.content_type,
                            preview: image.preview,
                            alt: String::new(),
                        });
                    });
                }
                Err(error) => last_error = Some(error),
            }
        }
        set_pending.set(false);
        set_status.set(last_error.unwrap_or_default());
    });
}

pub(super) fn read_composer_images(
    event: &web_sys::Event,
    set_attachments: WriteSignal<Vec<ComposerAttachment>>,
    set_pending: WriteSignal<bool>,
    set_status: WriteSignal<String>,
) {
    let Some(input) = event
        .target()
        .and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok())
    else {
        return;
    };
    let Some(file_list) = input.files() else {
        return;
    };
    let mut files = Vec::new();
    for index in 0..file_list.length() {
        if let Some(file) = file_list.get(index) {
            files.push(file);
        }
    }
    input.set_value("");
    add_composer_images(files, set_attachments, set_pending, set_status);
}

pub(super) fn clipboard_image_files(event: &web_sys::ClipboardEvent) -> Vec<web_sys::File> {
    let Some(data) = event.clipboard_data() else {
        return Vec::new();
    };
    if let Some(files) = data.files() {
        let mut out = Vec::new();
        for index in 0..files.length() {
            if let Some(file) = files.get(index) {
                if file.type_().starts_with("image/") {
                    out.push(file);
                }
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    let items = data.items();
    let mut out = Vec::new();
    for index in 0..items.length() {
        let Some(item) = items.get(index) else {
            continue;
        };
        if item.kind() == "file" {
            if let Ok(Some(file)) = item.get_as_file() {
                if file.type_().starts_with("image/") {
                    out.push(file);
                }
            }
        }
    }
    out
}

pub(super) fn utf16_to_byte(text: &str, offset: u32) -> usize {
    let mut units = 0u32;
    for (index, ch) in text.char_indices() {
        if units >= offset {
            return index;
        }
        units += ch.len_utf16() as u32;
    }
    text.len()
}

pub(super) fn byte_to_utf16(text: &str, byte: usize) -> u32 {
    let byte = byte.min(text.len());
    text[..byte].encode_utf16().count() as u32
}

pub(super) fn is_composer_token_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '@' | ':')
}

/// Repère le jeton `@compte` ou `#hashtag` sous le curseur. Pour les
/// mentions, accepte aussi les espaces afin de chercher par nom affiché.
pub(super) fn composer_token_at(
    text: &str,
    cursor_utf16: u32,
) -> Option<(u32, u32, char, String)> {
    let cursor = utf16_to_byte(text, cursor_utf16);
    let before = &text[..cursor];

    // Hashtag : pas d'espace dans un tag.
    let mut word_start = cursor;
    for (index, ch) in before.char_indices().rev() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            word_start = index;
        } else {
            break;
        }
    }
    if let Some(prefix) = before[..word_start].strip_suffix('#') {
        let _ = prefix;
        let query = before[word_start..].to_string();
        let mut end = cursor;
        for (index, ch) in text[cursor..].char_indices() {
            if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                end = cursor + index + ch.len_utf8();
            } else {
                break;
            }
        }
        return Some((
            byte_to_utf16(text, word_start - 1),
            byte_to_utf16(text, end),
            '#',
            query,
        ));
    }

    // Mention : le handle ou le nom affiché peut contenir des espaces.
    let at = before.rfind('@')?;
    if let Some(previous) = before[..at].chars().next_back() {
        if previous.is_alphanumeric() || matches!(previous, '_' | '/' | ':' | '@') {
            return None;
        }
    }
    let query = before[at + 1..].to_string();
    if query.ends_with(char::is_whitespace) || query.contains(['\n', '\r']) {
        return None;
    }
    if query.chars().count() > 80 {
        return None;
    }
    if !query.chars().all(|ch| {
        ch.is_alphanumeric()
            || ch.is_whitespace()
            || matches!(ch, '_' | '-' | '.' | '\'' | '’' | '@' | ':')
    }) {
        return None;
    }
    let mut end = cursor;
    for (index, ch) in text[cursor..].char_indices() {
        if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '\'' | '’' | '@' | ':') {
            end = cursor + index + ch.len_utf8();
        } else {
            break;
        }
    }
    Some((
        byte_to_utf16(text, at),
        byte_to_utf16(text, end),
        '@',
        query,
    ))
}

pub(super) fn composer_textarea_element() -> Option<web_sys::HtmlTextAreaElement> {
    web_sys::window()?
        .document()?
        .get_element_by_id("composer-textarea")?
        .dyn_into::<web_sys::HtmlTextAreaElement>()
        .ok()
}

pub(super) fn parse_px(value: &str) -> f64 {
    value.trim().trim_end_matches("px").parse::<f64>().unwrap_or(0.0)
}

/// Calcule la position du curseur dans le textarea (coordonnées viewport),
/// sa hauteur de ligne et la largeur disponible, via un miroir caché.
pub(super) fn composer_caret_viewport(
    textarea: &web_sys::HtmlTextAreaElement,
) -> Option<(f64, f64, f64, f64)> {
    let window = web_sys::window()?;
    let document = window.document()?;
    let computed = window.get_computed_style(textarea).ok().flatten()?;
    let mirror = document.create_element("div").ok()?.dyn_into::<web_sys::HtmlElement>().ok()?;
    let mirror_style = mirror.style();
    let properties = [
        "box-sizing",
        "border-top-width",
        "border-right-width",
        "border-bottom-width",
        "border-left-width",
        "padding-top",
        "padding-right",
        "padding-bottom",
        "padding-left",
        "font-style",
        "font-variant",
        "font-weight",
        "font-stretch",
        "font-size",
        "line-height",
        "font-family",
        "text-align",
        "text-transform",
        "letter-spacing",
        "word-spacing",
        "text-indent",
        "word-break",
        "overflow-wrap",
        "tab-size",
        "white-space",
    ];
    for property in properties {
        if let Ok(value) = computed.get_property_value(property) {
            let _ = mirror_style.set_property(property, &value);
        }
    }
    let _ = mirror_style.set_property("position", "absolute");
    let _ = mirror_style.set_property("visibility", "hidden");
    let _ = mirror_style.set_property("top", "0");
    let _ = mirror_style.set_property("left", "-9999px");
    let _ = mirror_style.set_property("height", "auto");
    let _ = mirror_style.set_property("min-height", "0");
    let _ = mirror_style.set_property("max-height", "none");
    let _ = mirror_style.set_property("overflow", "hidden");
    let _ = mirror_style.set_property("pointer-events", "none");
    let _ = mirror_style.set_property("white-space", "pre-wrap");
    let _ = mirror_style.set_property("overflow-wrap", "break-word");
    let _ = mirror_style.set_property("word-wrap", "break-word");
    let _ = mirror_style.set_property("width", &format!("{}px", textarea.offset_width()));

    let value = textarea.value();
    let selection = textarea
        .selection_start()
        .ok()
        .flatten()
        .unwrap_or_else(|| value.encode_utf16().count() as u32);
    let cursor = utf16_to_byte(&value, selection);
    let prefix = &value[..cursor];
    mirror.set_text_content(Some(prefix));
    let marker = document.create_element("span").ok()?.dyn_into::<web_sys::HtmlElement>().ok()?;
    marker.set_text_content(Some("\u{200b}"));
    mirror.append_child(&marker).ok()?;
    document.body()?.append_child(&mirror).ok()?;

    let border_top = parse_px(&computed.get_property_value("border-top-width").unwrap_or_default());
    let border_left = parse_px(&computed.get_property_value("border-left-width").unwrap_or_default());
    let font_size = parse_px(&computed.get_property_value("font-size").unwrap_or_default()).max(14.0);
    let line_height = {
        let height = marker.offset_height() as f64;
        if height > 0.0 {
            height
        } else {
            font_size * 1.25
        }
    };
    let rect = textarea.get_bounding_client_rect();
    let x = rect.left() + marker.offset_left() as f64 + border_left
        - textarea.scroll_left() as f64;
    let y = rect.top() + marker.offset_top() as f64 + border_top
        - textarea.scroll_top() as f64;
    let width = rect.width().clamp(240.0, 420.0);
    let _ = mirror.remove();
    Some((x, y, line_height, width))
}

/// Position de la liste de suggestions relativement à son ancre (sous le
/// textarea) pour qu'elle apparaisse juste sous le curseur sans décaler la
/// mise en page.
pub(super) fn composer_suggestion_position(
    textarea: &web_sys::HtmlTextAreaElement,
) -> Option<(f64, f64, f64)> {
    let (x, y, line_height, width) = composer_caret_viewport(textarea)?;
    let document = web_sys::window()?.document()?;
    let anchor = document
        .query_selector(".composer-suggestions-anchor")
        .ok()
        .flatten()?
        .get_bounding_client_rect();
    let mut left = x - anchor.left();
    let max_left = anchor.width() - width - 4.0;
    if left > max_left {
        left = max_left.max(0.0);
    }
    let top = y + line_height + 2.0 - anchor.top();
    Some((left, top, width))
}

pub(super) fn cancel_composer_suggest_timer(timer: RwSignal<Option<i32>>) {
    if let Some(id) = timer.get_untracked() {
        timer.set(None);
        if let Some(window) = web_sys::window() {
            let _ = window.clear_timeout_with_handle(id);
        }
    }
}

pub(super) fn clear_composer_suggestions(
    timer: RwSignal<Option<i32>>,
    generation: RwSignal<u32>,
    set_kind: WriteSignal<Option<String>>,
    set_items: WriteSignal<Vec<Value>>,
    set_index: WriteSignal<usize>,
    set_range: WriteSignal<Option<(u32, u32)>>,
) {
    generation.update(|value| *value = value.wrapping_add(1));
    cancel_composer_suggest_timer(timer);
    set_kind.set(None);
    set_items.set(Vec::new());
    set_index.set(0);
    set_range.set(None);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn request_composer_suggestions(
    text: &str,
    cursor: u32,
    session: Option<Session>,
    timer: RwSignal<Option<i32>>,
    generation: RwSignal<u32>,
    set_kind: WriteSignal<Option<String>>,
    set_items: WriteSignal<Vec<Value>>,
    set_index: WriteSignal<usize>,
    set_range: WriteSignal<Option<(u32, u32)>>,
) {
    cancel_composer_suggest_timer(timer);
    let Some((start, end, sigil, query)) = composer_token_at(text, cursor) else {
        clear_composer_suggestions(
            timer,
            generation,
            set_kind,
            set_items,
            set_index,
            set_range,
        );
        return;
    };
    let Some(session) = session else {
        clear_composer_suggestions(
            timer,
            generation,
            set_kind,
            set_items,
            set_index,
            set_range,
        );
        return;
    };
    let this_generation = generation.get_untracked().wrapping_add(1);
    generation.set(this_generation);
    set_kind.set(Some(sigil.to_string()));
    set_range.set(Some((start, end)));
    set_index.set(0);
    set_items.set(Vec::new());
    let full_query = format!("{sigil}{query}");
    let callback = Closure::<dyn FnMut()>::new(move || {
        let session = session.clone();
        let full_query = full_query.clone();
        spawn_local(async move {
            let result = async {
                let mut client =
                    Client::from_session(&session.relay, &session.actor, &session.token)?;
                client.suggest(&full_query).await
            }
            .await;
            if generation.get_untracked() != this_generation {
                return;
            }
            match result {
                Ok(value) => {
                    let items = if sigil == '@' {
                        value["accounts"].as_array().cloned().unwrap_or_default()
                    } else {
                        value["hashtags"].as_array().cloned().unwrap_or_default()
                    };
                    set_index.set(0);
                    set_items.set(items);
                }
                Err(_) => set_items.set(Vec::new()),
            }
        });
    });
    if let Some(window) = web_sys::window() {
        if let Ok(id) = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            180,
        ) {
            timer.set(Some(id));
        }
    }
    callback.forget();
}

#[allow(clippy::too_many_arguments)]
pub(super) fn accept_composer_suggestion(
    content: ReadSignal<String>,
    set_content: WriteSignal<String>,
    range: Option<(u32, u32)>,
    sigil: char,
    item: &Value,
    timer: RwSignal<Option<i32>>,
    generation: RwSignal<u32>,
    set_kind: WriteSignal<Option<String>>,
    set_items: WriteSignal<Vec<Value>>,
    set_index: WriteSignal<usize>,
    set_range: WriteSignal<Option<(u32, u32)>>,
) {
    let Some((start, end)) = range else {
        return;
    };
    let replacement = match sigil {
        '@' => item["handle"]
            .as_str()
            .map(str::trim)
            .filter(|handle| !handle.is_empty())
            .map(str::to_string)
            .unwrap_or_default(),
        '#' => {
            let tag = item["tag"].as_str().unwrap_or("").trim_start_matches('#');
            if tag.is_empty() {
                return;
            }
            format!("#{tag}")
        }
        _ => return,
    };
    let text = content.get_untracked();
    let start_byte = utf16_to_byte(&text, start);
    let end_byte = utf16_to_byte(&text, end);
    if start_byte > end_byte || end_byte > text.len() {
        return;
    }
    let trailing_space = text[end_byte..]
        .chars()
        .next()
        .map(char::is_whitespace)
        .unwrap_or(true);
    let insertion = if trailing_space {
        replacement
    } else {
        format!("{replacement} ")
    };
    let mut updated = String::with_capacity(text.len() + insertion.len());
    updated.push_str(&text[..start_byte]);
    updated.push_str(&insertion);
    updated.push_str(&text[end_byte..]);
    let cursor = byte_to_utf16(&updated, start_byte + insertion.len());
    set_content.set(updated);
    clear_composer_suggestions(
        timer,
        generation,
        set_kind,
        set_items,
        set_index,
        set_range,
    );
    let callback = Closure::<dyn FnMut()>::new(move || {
        if let Some(textarea) = composer_textarea_element() {
            let _ = textarea.focus();
            let _ = textarea.set_selection_range(cursor, cursor);
        }
    });
    if let Some(window) = web_sys::window() {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            0,
        );
    }
    callback.forget();
}

