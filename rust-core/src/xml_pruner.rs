use std::collections::HashMap;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

pub const MAX_ELEMENTS: usize = 80;
pub const MAX_LABEL_CHARS: usize = 60;
const MAX_STATIC_ELEMENTS: usize = 15;
const MAX_STATIC_RAW_CHARS: usize = 90;
const MAX_STATIC_LABEL_CHARS: usize = 40;
const DEDUP_PX: i32 = 4;
const OWN_PACKAGE_NAME: &str = "com.rustdive.app";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedElement {
    pub id: u32,
    pub label: String,
    pub flags: Vec<&'static str>,
    pub center: (i32, i32),
}

impl PrunedElement {
    pub fn is_interactive(&self) -> bool {
        self.flags
            .iter()
            .any(|f| matches!(*f, "edit" | "click" | "long_click" | "checkable" | "checked"))
    }
}

#[derive(Debug, Clone)]
pub struct PrunedUiTree {
    pub text: String,
    pub coords: HashMap<u32, (i32, i32)>,
    pub elements: Vec<PrunedElement>,
    pub element_count: usize,
    pub primary_package: Option<String>,
}

#[derive(Debug, Clone)]
struct RawNode {
    package: String,
    class: String,
    text: String,
    content_desc: String,
    resource_id: String,
    bounds: Option<(i32, i32, i32, i32)>,
    clickable: bool,
    long_clickable: bool,
    checkable: bool,
    checked: bool,
    scrollable: bool,
    editable: bool,
    focused: bool,
    enabled: bool,
    visible: bool,
    children: Vec<RawNode>,
}

impl RawNode {
    fn from_start(e: &BytesStart<'_>) -> Self {
        let mut node = Self {
            package: String::new(),
            class: String::new(),
            text: String::new(),
            content_desc: String::new(),
            resource_id: String::new(),
            bounds: None,
            clickable: false,
            long_clickable: false,
            checkable: false,
            checked: false,
            scrollable: false,
            editable: false,
            focused: false,
            enabled: true,
            visible: true,
            children: Vec::new(),
        };

        for attr in e.attributes().flatten() {
            let key = attr.key.as_ref();
            let val = match attr.unescape_value() {
                Ok(v) => v,
                Err(_) => continue,
            };
            let val_str = val.as_ref();
            match key {
                b"package" => node.package = val_str.to_string(),
                b"class" => node.class = val_str.to_string(),
                b"text" => node.text = val_str.to_string(),
                b"content-desc" => node.content_desc = val_str.to_string(),
                b"resource-id" => node.resource_id = val_str.to_string(),
                b"bounds" => node.bounds = parse_bounds(val_str),
                b"clickable" => node.clickable = val_str.eq_ignore_ascii_case("true"),
                b"long-clickable" => node.long_clickable = val_str.eq_ignore_ascii_case("true"),
                b"checkable" => node.checkable = val_str.eq_ignore_ascii_case("true"),
                b"checked" => node.checked = val_str.eq_ignore_ascii_case("true"),
                b"scrollable" => node.scrollable = val_str.eq_ignore_ascii_case("true"),
                b"editable" => node.editable = val_str.eq_ignore_ascii_case("true"),
                b"focused" => node.focused = val_str.eq_ignore_ascii_case("true"),
                b"enabled" => node.enabled = !val_str.eq_ignore_ascii_case("false"),
                b"visible-to-user" => node.visible = !val_str.eq_ignore_ascii_case("false"),
                _ => {}
            }
        }

        if node.class.contains("EditText") || node.class.contains("AutoCompleteTextView") {
            node.editable = true;
        }
        node
    }

    fn raw_label(&self) -> &str {
        let t = self.text.trim();
        if !t.is_empty() {
            return t;
        }
        let d = self.content_desc.trim();
        if !d.is_empty() {
            return d;
        }
        ""
    }

    fn label_text(&self, max_chars: usize) -> String {
        normalize_and_truncate(self.raw_label(), max_chars)
    }

    fn short_resource_id(&self) -> String {
        let rid = self.resource_id.trim();
        if rid.is_empty() {
            return String::new();
        }
        let suffix = rid.rsplit('/').next().unwrap_or(rid).trim();
        if suffix.is_empty() {
            String::new()
        } else {
            normalize_and_truncate(&format!("#{suffix}"), MAX_LABEL_CHARS)
        }
    }

    fn is_container_class(&self) -> bool {
        let short = self.class.rsplit('.').next().unwrap_or(self.class.as_str());
        matches!(
            short,
            "FrameLayout"
                | "LinearLayout"
                | "RelativeLayout"
                | "ConstraintLayout"
                | "CoordinatorLayout"
                | "ViewGroup"
                | "View"
                | "RecyclerView"
                | "ListView"
                | "GridView"
                | "ScrollView"
                | "HorizontalScrollView"
                | "NestedScrollView"
                | "CardView"
                | "MaterialCardView"
                | "ViewPager"
                | "ViewPager2"
                | "Toolbar"
                | "ActionBar"
                | "AppBarLayout"
                | "CollapsingToolbarLayout"
                | "DrawerLayout"
                | "TableLayout"
                | "TableRow"
                | "ComposeView"
                | "AndroidComposeView"
                | "Surface"
        )
    }

    fn has_labeled_descendant(&self) -> bool {
        for child in &self.children {
            if !child.visible || child.package == OWN_PACKAGE_NAME {
                continue;
            }
            if !child.raw_label().is_empty() || child.editable || child.has_labeled_descendant() {
                return true;
            }
        }
        false
    }
}

fn normalize_and_truncate(input: &str, max_chars: usize) -> String {
    let collapsed: String = input.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

fn parse_bounds(bounds: &str) -> Option<(i32, i32, i32, i32)> {
    let trimmed = bounds.trim();
    let rest = trimmed.strip_prefix('[')?;
    let (first, second) = rest.split_once("][")?;
    let second = second.strip_suffix(']')?;
    let (x1s, y1s) = first.split_once(',')?;
    let (x2s, y2s) = second.split_once(',')?;
    let x1: i32 = x1s.trim().parse().ok()?;
    let y1: i32 = y1s.trim().parse().ok()?;
    let x2: i32 = x2s.trim().parse().ok()?;
    let y2: i32 = y2s.trim().parse().ok()?;
    if x2 > x1 && y2 > y1 {
        Some((x1, y1, x2, y2))
    } else {
        None
    }
}

fn extract_xml_slice(raw: &str) -> Result<&str, String> {
    let start = raw
        .find("<hierarchy")
        .or_else(|| raw.find("<?xml"))
        .or_else(|| raw.find('<'))
        .ok_or_else(|| "UI XML çıktısında geçerli bir XML başlangıcı bulunamadı.".to_string())?;
    let sliced = &raw[start..];
    if let Some(end_idx) = sliced.rfind("</hierarchy>") {
        Ok(&sliced[..end_idx + "</hierarchy>".len()])
    } else if let Some(last_gt) = sliced.rfind('>') {
        Ok(&sliced[..=last_gt])
    } else {
        Err("UI XML çıktısı eksik veya bozuk.".to_string())
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct InheritedFlags {
    clickable: bool,
    long_clickable: bool,
    checkable: bool,
    checked: bool,
}

fn collect_elements(
    node: &RawNode,
    inherited: InheritedFlags,
    out: &mut Vec<PrunedElement>,
    seen: &mut Vec<(String, (i32, i32))>,
) {
    if !node.visible || node.package == OWN_PACKAGE_NAME {
        return;
    }

    let valid_bounds = node.bounds;
    let effective_clickable = node.clickable || inherited.clickable;
    let effective_long_clickable = node.long_clickable || inherited.long_clickable;
    let effective_checkable = node.checkable || inherited.checkable;
    let effective_checked = node.checked || inherited.checked;

    let raw_lbl = node.raw_label();
    let has_labeled_desc = node.has_labeled_descendant();
    let is_directly_interactive =
        node.clickable || node.long_clickable || node.checkable || node.editable;
    let is_effectively_interactive = node.editable
        || effective_clickable
        || effective_long_clickable
        || effective_checkable
        || effective_checked;
    let is_container = node.is_container_class();

    let mut emitted_self = false;
    let child_inherited = InheritedFlags {
        clickable: effective_clickable,
        long_clickable: effective_long_clickable,
        checkable: effective_checkable,
        checked: effective_checked,
    };

    if let Some((x1, y1, x2, y2)) = valid_bounds {
        let center = ((x1 + x2) / 2, (y1 + y2) / 2);

        // Drop long non-interactive static descriptions (app blurbs, legal text, subtitles).
        let is_bloated_static =
            !is_effectively_interactive && raw_lbl.chars().count() > MAX_STATIC_RAW_CHARS;

        let should_emit = if is_bloated_static {
            false
        } else if node.editable {
            true
        } else if !raw_lbl.is_empty() {
            !(is_container && has_labeled_desc && !is_directly_interactive)
        } else if is_directly_interactive && !has_labeled_desc {
            true
        } else if node.scrollable && !has_labeled_desc {
            true
        } else {
            false
        };

        let defer_to_children = !node.editable
            && raw_lbl.is_empty()
            && is_container
            && has_labeled_desc;

        if should_emit && !defer_to_children {
            let max_lbl = if is_effectively_interactive {
                MAX_LABEL_CHARS
            } else {
                MAX_STATIC_LABEL_CHARS
            };
            let label_clean = node.label_text(max_lbl);
            let final_label = if !label_clean.is_empty() {
                label_clean
            } else {
                node.short_resource_id()
            };

            let mut flags = Vec::new();
            if node.editable {
                flags.push("edit");
            }
            if effective_clickable {
                flags.push("click");
            }
            if effective_long_clickable && !effective_clickable {
                flags.push("long_click");
            }
            if effective_checkable && effective_checked {
                flags.push("checked");
            } else if effective_checkable {
                flags.push("checkable");
            } else if effective_checked {
                flags.push("checked");
            }
            if node.scrollable && !has_labeled_desc {
                flags.push("scroll");
            }
            if node.focused {
                flags.push("focus");
            }
            if !node.enabled {
                flags.push("disabled");
            }

            let is_useful = !final_label.is_empty() || node.editable || !flags.is_empty();
            if is_useful {
                let is_dup = seen.iter().any(|(l, (sx, sy))| {
                    l == &final_label
                        && (sx - center.0).abs() <= DEDUP_PX
                        && (sy - center.1).abs() <= DEDUP_PX
                });
                if !is_dup {
                    seen.push((final_label.clone(), center));
                    out.push(PrunedElement {
                        id: 0, // assigned after interactive/static filtering
                        label: final_label,
                        flags,
                        center,
                    });
                    emitted_self = true;
                }
            }
        }
    }

    let next_inherited = if emitted_self {
        InheritedFlags::default()
    } else {
        child_inherited
    };

    for child in &node.children {
        collect_elements(child, next_inherited, out, seen);
    }
}

pub fn prune_xml(raw_xml: &str) -> Result<PrunedUiTree, String> {
    let xml = extract_xml_slice(raw_xml)?;
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut stack: Vec<RawNode> = Vec::new();
    let mut roots: Vec<RawNode> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                if e.name().as_ref() == b"node" {
                    stack.push(RawNode::from_start(e));
                }
            }
            Ok(Event::Empty(ref e)) => {
                if e.name().as_ref() == b"node" {
                    let node = RawNode::from_start(e);
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(node);
                    } else {
                        roots.push(node);
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                if e.name().as_ref() == b"node" {
                    if let Some(node) = stack.pop() {
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(node);
                        } else {
                            roots.push(node);
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("XML ayrıştırma hatası: {err}")),
            _ => {}
        }
    }

    let mut pkg_counts: HashMap<String, usize> = HashMap::new();
    for root in &roots {
        collect_package_counts(root, &mut pkg_counts);
    }
    let primary_package = pkg_counts
        .into_iter()
        .max_by(|(p1, c1), (p2, c2)| c1.cmp(c2).then_with(|| p2.cmp(p1)))
        .map(|(pkg, _)| pkg);

    let mut collected = Vec::new();
    let mut seen = Vec::new();
    for root in &roots {
        collect_elements(root, InheritedFlags::default(), &mut collected, &mut seen);
    }

    // Limit static clutter and guarantee interactive elements are never crowded out of MAX_ELEMENTS.
    let interactive_count = collected.iter().filter(|e| e.is_interactive()).count();
    let static_budget = MAX_ELEMENTS
        .saturating_sub(interactive_count)
        .min(MAX_STATIC_ELEMENTS);

    let mut elements = Vec::with_capacity(collected.len().min(MAX_ELEMENTS));
    let mut kept_static = 0usize;
    let mut dropped = 0usize;

    for mut el in collected {
        if el.is_interactive() {
            if elements.len() < MAX_ELEMENTS {
                el.id = (elements.len() as u32) + 1;
                elements.push(el);
            } else {
                dropped += 1;
            }
        } else if kept_static < static_budget && elements.len() < MAX_ELEMENTS {
            kept_static += 1;
            el.id = (elements.len() as u32) + 1;
            elements.push(el);
        } else {
            dropped += 1;
        }
    }

    let mut coords = HashMap::with_capacity(elements.len());
    let mut lines = Vec::with_capacity(elements.len() + 1);

    for el in &elements {
        coords.insert(el.id, el.center);
        lines.push(format_element_line(el));
    }

    if dropped > 0 {
        lines.push(format!("... (+{dropped} öğe daha)"));
    }

    let text = if lines.is_empty() {
        "(Ekranda etkileşimli veya metin içeren öğe bulunamadı)".to_string()
    } else {
        lines.join("\n")
    };

    let element_count = elements.len();
    Ok(PrunedUiTree {
        text,
        coords,
        elements,
        element_count,
        primary_package,
    })
}

fn collect_package_counts(node: &RawNode, counts: &mut HashMap<String, usize>) {
    if !node.visible || node.package == OWN_PACKAGE_NAME {
        return;
    }
    let pkg = node.package.trim();
    if !pkg.is_empty() {
        *counts.entry(pkg.to_string()).or_insert(0) += 1;
    }
    for child in &node.children {
        collect_package_counts(child, counts);
    }
}

pub fn element_signature(el: &PrunedElement) -> String {
    let escaped_label = el.label.replace('"', "\\\"");
    if el.flags.is_empty() {
        format!("\"{escaped_label}\"")
    } else {
        format!("\"{escaped_label}\" ({})", el.flags.join(", "))
    }
}

pub fn format_element_line(el: &PrunedElement) -> String {
    format!("[{}] {}", el.id, element_signature(el))
}

/// Computes a compact UI tree diff when `prev` and `curr` belong to the same app and share
/// strictly more than 50% of their elements. Returns `None` if a full tree should be sent instead.
pub fn compute_ui_diff(prev: &PrunedUiTree, curr: &PrunedUiTree) -> Option<String> {
    let same_app = match (&prev.primary_package, &curr.primary_package) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };
    compute_ui_diff_for_app(prev, curr, same_app)
}

pub fn compute_ui_diff_for_app(
    prev: &PrunedUiTree,
    curr: &PrunedUiTree,
    same_app: bool,
) -> Option<String> {
    if !same_app || prev.elements.len() < 4 || curr.elements.len() < 4 {
        return None;
    }

    let mut prev_by_sig: HashMap<String, Vec<&PrunedElement>> = HashMap::new();
    for el in &prev.elements {
        prev_by_sig.entry(element_signature(el)).or_default().push(el);
    }

    let mut seen_counts: HashMap<String, usize> = HashMap::new();
    let mut common_count = 0usize;
    let mut added: Vec<&PrunedElement> = Vec::new();
    let mut shifted_interactive: Vec<&PrunedElement> = Vec::new();

    for el in &curr.elements {
        let sig = element_signature(el);
        let occ = seen_counts.entry(sig.clone()).or_insert(0);
        if let Some(prev_list) = prev_by_sig.get(&sig) {
            if let Some(prev_el) = prev_list.get(*occ) {
                common_count += 1;
                if el.is_interactive() && prev_el.id != el.id {
                    shifted_interactive.push(el);
                }
                *occ += 1;
                continue;
            }
        }
        *occ += 1;
        added.push(el);
    }

    let max_len = prev.elements.len().max(curr.elements.len());
    if common_count * 2 <= max_len {
        return None;
    }

    let mut removed: Vec<&PrunedElement> = Vec::new();
    let mut prev_seen: HashMap<String, usize> = HashMap::new();
    for el in &prev.elements {
        let sig = element_signature(el);
        let occ = prev_seen.entry(sig.clone()).or_insert(0);
        let curr_count = seen_counts.get(&sig).copied().unwrap_or(0);
        if *occ >= curr_count {
            removed.push(el);
        }
        *occ += 1;
    }

    let diff = if added.is_empty() && removed.is_empty() && shifted_interactive.is_empty() {
        "DEĞİŞİKLİK:\n(ekran değişmedi; tüm öğeler ve ID'ler aynı)".to_string()
    } else {
        let mut lines = vec!["DEĞİŞİKLİK:".to_string()];
        for el in &added {
            lines.push(format!("+ {}", format_element_line(el)));
        }
        const MAX_REMOVED_LINES: usize = 20;
        for el in removed.iter().take(MAX_REMOVED_LINES) {
            let escaped = el.label.replace('"', "\\\"");
            lines.push(format!("- \"{escaped}\""));
        }
        if removed.len() > MAX_REMOVED_LINES {
            lines.push(format!("... (+{} kaldırılan öğe daha)", removed.len() - MAX_REMOVED_LINES));
        }
        for el in &shifted_interactive {
            lines.push(format!("~ {}", format_element_line(el)));
        }
        let new_clickable: Vec<String> = added
            .iter()
            .filter(|el| el.is_interactive())
            .take(15)
            .map(|el| {
                let escaped = el.label.replace('"', "\\\"");
                format!("[{}] \"{escaped}\"", el.id)
            })
            .collect();
        if !new_clickable.is_empty() {
            lines.push(format!("Yeni tıklanabilir ID'ler: {}", new_clickable.join(", ")));
        }
        lines.join("\n")
    };

    if diff.len() >= curr.text.len() {
        return None;
    }
    Some(diff)
}

/// Decodes a screenshot (PNG/JPEG), scales it so its longest edge is at most `max_dim`,
/// and encodes it as RGB8 JPEG at the requested `quality` (1..=100).
pub fn compress_screenshot_to_jpeg(
    raw_bytes: &[u8],
    max_dim: u32,
    quality: u8,
) -> Result<(Vec<u8>, u32, u32), String> {
    let img = image::load_from_memory(raw_bytes)
        .map_err(|e| format!("Ekran görüntüsü çözümlenemedi: {e}"))?;

    let (w, h) = (img.width(), img.height());
    let resized = if w > max_dim || h > max_dim {
        img.resize(max_dim, max_dim, FilterType::Triangle)
    } else {
        img
    };

    let out_w = resized.width();
    let out_h = resized.height();
    let rgb = resized.to_rgb8();

    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
    encoder
        .encode(rgb.as_raw(), out_w, out_h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("JPEG sıkıştırma hatası: {e}"))?;

    Ok((out, out_w, out_h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    #[test]
    fn prunes_large_xml_by_over_85_percent_and_preserves_coords() {
        let mut raw = String::from(
            r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node index="0" class="android.widget.FrameLayout" bounds="[0,0][1080,2400]" clickable="false" visible-to-user="true">
"#,
        );
        for i in 0..220 {
            raw.push_str(&format!(
                r#"    <node index="{i}" class="android.widget.LinearLayout" package="com.example.settings" content-desc="" text="" resource-id="" checkable="false" checked="false" clickable="false" enabled="true" focusable="false" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" visible-to-user="true" bounds="[0,0][1080,2400]" />
"#
            ));
        }
        raw.push_str(
            r#"    <node index="300" class="android.widget.EditText" text="Ara" resource-id="com.android.settings:id/search" clickable="true" bounds="[100,100][980,220]" />
    <node index="301" class="android.widget.LinearLayout" clickable="true" bounds="[0,300][1080,460]">
      <node index="0" class="android.widget.TextView" text="Ayarlar" clickable="false" bounds="[120,340][500,420]" />
    </node>
    <node index="302" class="android.widget.LinearLayout" clickable="true" checkable="true" checked="true" bounds="[0,500][1080,660]">
      <node index="0" class="android.widget.TextView" text="Wi-Fi" clickable="false" bounds="[120,540][400,620]" />
    </node>
    <node index="303" class="android.widget.TextView" text="Gizli Öğe" visible-to-user="false" bounds="[0,700][400,760]" />
    <node index="304" class="android.widget.TextView" text="Sıfır Alan" visible-to-user="true" bounds="[100,800][100,800]" />
  </node>
</hierarchy>UI hierchary dumped to: /dev/tty"#,
        );

        assert!(raw.len() > 30_000, "fixture should exceed 30KB, got {}", raw.len());
        let pruned = prune_xml(&raw).expect("prune should succeed");

        let reduction = 1.0 - (pruned.text.len() as f64 / raw.len() as f64);
        assert!(
            reduction > 0.85,
            "expected >85% reduction, got {:.2}% (raw={}, pruned={})",
            reduction * 100.0,
            raw.len(),
            pruned.text.len()
        );

        assert!(pruned.text.contains(r#"[1] "Ara" (edit, click)"#), "got:\n{}", pruned.text);
        assert!(pruned.text.contains(r#"[2] "Ayarlar" (click)"#), "got:\n{}", pruned.text);
        assert!(pruned.text.contains(r#"[3] "Wi-Fi" (click, checked)"#), "got:\n{}", pruned.text);
        assert!(!pruned.text.contains("Gizli Öğe"));
        assert!(!pruned.text.contains("Sıfır Alan"));

        assert_eq!(pruned.coords.get(&1), Some(&(540, 160)));
        assert_eq!(pruned.coords.get(&2), Some(&(310, 380)));
        assert_eq!(pruned.coords.get(&3), Some(&(260, 580)));
        assert_eq!(pruned.elements.len(), 3);
    }

    #[test]
    fn excludes_own_rustdive_overlay_nodes() {
        let xml = r#"<hierarchy>
            <node package="com.rustdive.app" class="android.widget.FrameLayout" bounds="[0,0][1080,200]">
                <node package="com.rustdive.app" class="android.widget.Button" text="Durdur" clickable="true" bounds="[800,50][1040,150]" />
            </node>
            <node package="com.android.settings" class="android.widget.Button" text="Bluetooth" clickable="true" bounds="[100,400][500,500]" />
        </hierarchy>"#;
        let pruned = prune_xml(xml).unwrap();
        assert_eq!(pruned.element_count, 1);
        assert!(pruned.text.contains("Bluetooth"));
        assert!(!pruned.text.contains("Durdur"));
    }

    #[test]
    fn handles_turkish_unicode_truncation_at_60_chars_without_panicking() {
        let long_tr = "İstanbul'da çağdaş öğretim görevlileri güneşli şafakta üzüm topluyor çğıİöşüÇĞÖŞÜ".repeat(3);
        let xml = format!(
            r#"<hierarchy><node class="android.widget.TextView" text="{long_tr}" clickable="true" bounds="[0,0][500,100]" /></hierarchy>"#
        );
        let pruned = prune_xml(&xml).unwrap();
        assert_eq!(pruned.element_count, 1);
        assert!(pruned.elements[0].label.chars().count() <= MAX_LABEL_CHARS + 1);
        assert!(pruned.text.contains('…'));
        assert!(pruned.text.contains("İstanbul"));
    }

    #[test]
    fn caps_at_80_elements_and_prunes_bloated_static_text() {
        let mut xml = String::from("<hierarchy>");
        xml.push_str(
            r#"<node class="android.widget.TextView" text="Bu çok uzun bir statik açıklama paragrafıdır ve tıklanamaz olduğu için modele gereksiz token yükü oluşturmamalıdır, bu yüzden tamamen atılmalıdır." clickable="false" bounds="[0,0][900,80]" />"#,
        );
        for i in 0..30 {
            let y1 = 100 + i * 20;
            xml.push_str(&format!(
                r#"<node class="android.widget.TextView" text="Statik {i}" clickable="false" bounds="[0,{y1}][300,{}]" />"#,
                y1 + 15
            ));
        }
        for i in 0..85 {
            let y1 = 800 + i * 15;
            xml.push_str(&format!(
                r#"<node class="android.widget.Button" text="Buton {i}" clickable="true" bounds="[0,{y1}][300,{}]" />"#,
                y1 + 12
            ));
        }
        xml.push_str("</hierarchy>");

        let pruned = prune_xml(&xml).unwrap();
        assert_eq!(pruned.element_count, MAX_ELEMENTS);
        assert!(!pruned.text.contains("gereksiz token yükü"));
        assert!(pruned.elements.iter().all(|e| e.is_interactive()));
        assert!(pruned.text.contains("öğe daha)"));
    }

    #[test]
    fn keeps_empty_edittext_and_icon_button_with_short_id() {
        let xml = r#"<hierarchy>
            <node class="android.widget.EditText" text="" content-desc="" clickable="true" bounds="[0,0][600,100]" />
            <node class="android.widget.ImageButton" text="" content-desc="" resource-id="com.app:id/search_btn" clickable="true" bounds="[620,0][720,100]" />
        </hierarchy>"#;
        let pruned = prune_xml(xml).unwrap();
        assert_eq!(pruned.element_count, 2);
        assert!(pruned.text.contains(r#"[1] "" (edit, click)"#), "{}", pruned.text);
        assert!(pruned.text.contains(r##"[2] "#search_btn" (click)"##), "{}", pruned.text);
    }

    #[test]
    fn deduplicates_identical_label_and_near_center() {
        let xml = r#"<hierarchy>
            <node class="android.widget.Button" text="Tamam" clickable="true" bounds="[100,100][300,200]" />
            <node class="android.widget.Button" text="Tamam" clickable="true" bounds="[102,101][302,201]" />
        </hierarchy>"#;
        let pruned = prune_xml(xml).unwrap();
        assert_eq!(pruned.element_count, 1);
    }

    #[test]
    fn compresses_large_png_to_max_720px_jpeg() {
        let img = RgbaImage::from_fn(1440, 2560, |x, y| {
            Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
        });
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .unwrap();

        let (jpeg, w, h) = compress_screenshot_to_jpeg(&png_bytes, 720, 60).unwrap();
        assert!(w <= 720 && h <= 720, "expected <=720, got {w}x{h}");
        assert_eq!(h, 720);
        assert_eq!(w, 405);
        assert!(jpeg.starts_with(&[0xFF, 0xD8, 0xFF]), "expected JPEG SOI header");
        assert!(jpeg.len() < png_bytes.len());
    }

    #[test]
    fn compute_ui_diff_returns_compact_diff_on_same_app_high_overlap_and_none_otherwise() {
        let make_xml = |pkg: &str, items: &[(&str, i32)]| -> String {
            let mut s = String::from("<hierarchy>");
            for (label, y) in items {
                s.push_str(&format!(
                    r#"<node package="{pkg}" class="android.widget.Button" text="{label}" clickable="true" bounds="[0,{y}][500,{}]" />"#,
                    y + 40
                ));
            }
            s.push_str("</hierarchy>");
            s
        };

        let prev = prune_xml(&make_xml(
            "com.example.browser",
            &[
                ("Geri", 100),
                ("İleri", 200),
                ("Yenile", 300),
                ("Sekmeler", 400),
                ("Ayarlar", 500),
                ("Eski Öğe", 600),
            ],
        ))
        .unwrap();
        assert_eq!(prev.primary_package.as_deref(), Some("com.example.browser"));

        // Same app, 5/6 overlap (>50%) with 1 added & 1 removed element -> compact diff!
        let curr_same = prune_xml(&make_xml(
            "com.example.browser",
            &[
                ("Geri", 100),
                ("İleri", 200),
                ("Yenile", 300),
                ("Sekmeler", 400),
                ("Ayarlar", 500),
                ("Yeni Öğe", 600),
            ],
        ))
        .unwrap();
        let diff = compute_ui_diff(&prev, &curr_same).expect("expected diff");
        assert!(diff.starts_with("DEĞİŞİKLİK:\n"), "got: {diff}");
        assert!(diff.contains("+ [6] \"Yeni Öğe\" (click)"), "got: {diff}");
        assert!(diff.contains("- \"Eski Öğe\""), "got: {diff}");
        assert!(diff.contains("Yeni tıklanabilir ID'ler: [6] \"Yeni Öğe\""), "got: {diff}");
        assert!(diff.len() < curr_same.text.len());

        // Different app -> None (must send full tree)
        let curr_other_app = prune_xml(&make_xml(
            "com.other.app",
            &[
                ("Geri", 100),
                ("İleri", 200),
                ("Yenile", 300),
                ("Sekmeler", 400),
                ("Ayarlar", 500),
                ("Yeni Öğe", 600),
            ],
        ))
        .unwrap();
        assert!(compute_ui_diff(&prev, &curr_other_app).is_none());

        // Same app, <=50% overlap (3/6) -> None
        let curr_low_overlap = prune_xml(&make_xml(
            "com.example.browser",
            &[
                ("Geri", 100),
                ("İleri", 200),
                ("Yenile", 300),
                ("Farklı 1", 400),
                ("Farklı 2", 500),
                ("Farklı 3", 600),
            ],
        ))
        .unwrap();
        assert!(compute_ui_diff(&prev, &curr_low_overlap).is_none());

        // Identical screen -> ultra-compact unchanged notice
        let unchanged = compute_ui_diff(&prev, &prev).expect("expected unchanged diff");
        assert!(unchanged.contains("ekran değişmedi"));
    }
}
