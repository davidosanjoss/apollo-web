use super::css::attr;

pub const MAX_CONTROLS: usize = 64;
pub const MAX_FORM_TEXT: usize = 256;
/// Internal attributes attached by the script DOM when exporting to layout;
/// scripts never see them.
pub const HANDLE_ATTRIBUTE: &str = "\u{1}handle";
pub const VALUE_ATTRIBUTE: &str = "\u{1}value";

#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Form {
    pub action: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ControlKind {
    Text,
    Password,
    Submit,
    ScriptButton,
}

impl ControlKind {
    pub fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::Password)
    }
}

#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Control {
    pub form: Option<usize>,
    pub kind: ControlKind,
    pub name: String,
    pub label: String,
    pub value: String,
    /// Element handle inside a live JavaScript document, when scripting is active.
    #[cfg_attr(feature = "serde", serde(default))]
    pub handle: Option<u32>,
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
            form: None,
            kind: ControlKind::ScriptButton,
            name: id.to_owned(),
            label: if label.is_empty() {
                id.to_owned()
            } else {
                label
            },
            value: String::new(),
            handle: parse_handle(attrs),
        })
    }

    /// Editable inputs and `<input type="submit">` on pages with JavaScript,
    /// whether or not they sit inside a GET `<form>`.
    pub(super) fn script_input(
        form: Option<usize>,
        tag: &str,
        attrs: &[(String, String)],
        children: &[crate::Node],
    ) -> Option<Self> {
        if attrs.iter().any(|(name, _)| name == "disabled") {
            return None;
        }
        let kind = match tag {
            "textarea" => ControlKind::Text,
            "input" => match attr(attrs, "type")
                .unwrap_or("text")
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "" | "text" | "search" | "email" | "tel" | "url" | "number" => ControlKind::Text,
                "password" => ControlKind::Password,
                "submit" => ControlKind::Submit,
                _ => return None,
            },
            _ => return None,
        };
        let name = attr(attrs, "name").unwrap_or_default();
        let value = attr(attrs, VALUE_ATTRIBUTE).map_or_else(
            || {
                if tag == "textarea" {
                    crate::render_text(children)
                } else {
                    attr(attrs, "value").unwrap_or_default().to_owned()
                }
            },
            str::to_owned,
        );
        let label = match kind {
            ControlKind::Text | ControlKind::Password => attr(attrs, "placeholder")
                .or_else(|| attr(attrs, "aria-label"))
                .unwrap_or(name)
                .to_owned(),
            ControlKind::Submit => attr(attrs, "value")
                .filter(|value| !value.is_empty())
                .unwrap_or("Enviar")
                .to_owned(),
            ControlKind::ScriptButton => return None,
        };
        Some(Self {
            form,
            kind,
            name: clean(name),
            label: clean(&label),
            value: clean(&value),
            handle: parse_handle(attrs),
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
            ControlKind::Text | ControlKind::Password => attr(attrs, "placeholder")
                .or_else(|| attr(attrs, "aria-label"))
                .unwrap_or(name)
                .to_owned(),
            ControlKind::Submit if tag == "button" => crate::render_text(children),
            ControlKind::ScriptButton => return None,
            ControlKind::Submit => attr(attrs, "value").unwrap_or("Enviar").to_owned(),
        };
        Some(Self {
            form: Some(form),
            kind,
            name: clean(name),
            label: clean(&label),
            value: clean(value),
            handle: None,
        })
    }
}

fn parse_handle(attrs: &[(String, String)]) -> Option<u32> {
    attr(attrs, HANDLE_ATTRIBUTE)?.parse().ok()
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
