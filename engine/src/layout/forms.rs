use super::css::attr;

pub const MAX_CONTROLS: usize = 64;
pub const MAX_FORM_TEXT: usize = 256;

#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Form {
    pub action: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ControlKind {
    Text,
    Submit,
    ScriptButton,
}

#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Control {
    pub form: usize,
    pub kind: ControlKind,
    pub name: String,
    pub label: String,
    pub value: String,
}

impl Control {
    pub(super) fn script_button(
        attrs: &[(String, String)],
        children: &[crate::Node],
    ) -> Option<Self> {
        let id = attr(attrs, "id").filter(|id| valid_script_id(id))?;
        if !attr(attrs, "type").is_some_and(|kind| kind.eq_ignore_ascii_case("button"))
            || attr(attrs, "disabled").is_some()
        {
            return None;
        }
        let label = clean(&crate::render_text(children));
        Some(Self {
            form: 0,
            kind: ControlKind::ScriptButton,
            name: id.to_owned(),
            label: if label.is_empty() {
                id.to_owned()
            } else {
                label
            },
            value: String::new(),
        })
    }

    pub(super) fn from_node(
        form: usize,
        tag: &str,
        attrs: &[(String, String)],
        children: &[crate::Node],
    ) -> Option<Self> {
        if attrs.iter().any(|(name, _)| name == "disabled") {
            return None;
        }
        let kind = match (
            tag,
            attr(attrs, "type")
                .unwrap_or(if tag == "button" { "submit" } else { "text" })
                .to_ascii_lowercase()
                .as_str(),
        ) {
            ("input", "text" | "search") => ControlKind::Text,
            ("input" | "button", "submit") => ControlKind::Submit,
            _ => return None,
        };
        let name = attr(attrs, "name").unwrap_or_default();
        let value = attr(attrs, "value").unwrap_or_default();
        let label = match kind {
            ControlKind::Text => attr(attrs, "placeholder")
                .or_else(|| attr(attrs, "aria-label"))
                .unwrap_or(name)
                .to_owned(),
            ControlKind::Submit if tag == "button" => crate::render_text(children),
            ControlKind::ScriptButton => return None,
            ControlKind::Submit => attr(attrs, "value").unwrap_or("Enviar").to_owned(),
        };
        Some(Self {
            form,
            kind,
            name: clean(name),
            label: clean(&label),
            value: clean(value),
        })
    }
}

fn clean(value: &str) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_FORM_TEXT)
        .collect()
}

pub fn valid_script_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}
