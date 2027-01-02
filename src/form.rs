//! Form controls: their state, and form submission (WHATWG HTML section 4.10).

use crate::dom::{Document, NodeId, ROOT};
use crate::net::Request;
use crate::url::{Url, form_encode};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Text,
    Password,
    TextArea,
    /// Submits the form.
    Submit,
    /// Does nothing without scripts.
    Button,
    Checkbox,
    Radio,
    Select,
    Hidden,
}

impl Control {
    pub fn is_editable(self) -> bool {
        matches!(self, Control::Text | Control::Password | Control::TextArea)
    }
}

pub fn control(doc: &Document, id: NodeId) -> Option<Control> {
    // Most elements are none, and this is asked a lot.
    if !matches!(doc.tag(id), "input" | "button" | "select" | "textarea") {
        return None;
    }
    let kind = doc.attr(id, "type").unwrap_or_default().to_ascii_lowercase();
    Some(match (doc.tag(id), kind.as_str()) {
        ("textarea", _) => Control::TextArea,
        ("select", _) => Control::Select,
        ("button", "button" | "reset") | ("input", "button" | "reset" | "file") => Control::Button,
        ("button", _) | ("input", "submit" | "image") => Control::Submit,
        ("input", "checkbox") => Control::Checkbox,
        ("input", "radio") => Control::Radio,
        ("input", "hidden") => Control::Hidden,
        ("input", "password") => Control::Password,
        ("input", _) => Control::Text,
        _ => return None,
    })
}

pub fn is_disabled(doc: &Document, id: NodeId) -> bool {
    doc.attr(id, "disabled").is_some()
}

pub fn value(doc: &Document, id: NodeId) -> String {
    if let Some(value) = doc.values.get(&id) {
        return value.clone();
    }
    match doc.tag(id) {
        "textarea" => doc.children(id).filter_map(|n| doc.text_span(n)).map(|s| doc.str(s)).collect(),
        "option" => doc.attr(id, "value").map_or_else(|| doc.text_content(id), str::to_string),
        "select" => selected_option(doc, id).map(|o| value(doc, o)).unwrap_or_default(),
        _ => doc.attr(id, "value").unwrap_or_default().to_string(),
    }
}

/// The text shown on a button or a closed select box.
pub fn label(doc: &Document, id: NodeId) -> String {
    let named = || doc.attr(id, "aria-label").or(doc.attr(id, "title")).or(doc.attr(id, "alt"));
    let text = match doc.tag(id) {
        "select" => return selected_option(doc, id).map(|o| doc.text_content(o)).unwrap_or_default(),
        "button" => doc.text_content(id),
        _ => value(doc, id),
    };
    match (text.is_empty(), named()) {
        (false, _) => text,
        (true, Some(name)) => name.to_string(),
        (true, None) if control(doc, id) == Some(Control::Submit) => "Submit".into(),
        (true, None) => "Button".into(),
    }
}

/// Whether a checkbox, radio button or option is chosen.
pub fn is_checked(doc: &Document, id: NodeId) -> bool {
    let attr = if doc.tag(id) == "option" { "selected" } else { "checked" };
    doc.checked.get(&id).copied().unwrap_or_else(|| doc.attr(id, attr).is_some())
}

/// Reacts to a click on a checkbox or radio button.
pub fn toggle(doc: &mut Document, id: NodeId) {
    if control(doc, id) == Some(Control::Checkbox) {
        doc.checked.insert(id, !is_checked(doc, id));
        return;
    }
    let (name, form) = (doc.attr(id, "name"), owner(doc, id));
    let in_group =
        |n: &NodeId| control(doc, *n) == Some(Control::Radio) && doc.attr(*n, "name") == name && owner(doc, *n) == form;
    let group: Vec<NodeId> = doc.descendants(ROOT).filter(in_group).collect();
    for radio in group {
        doc.checked.insert(radio, radio == id);
    }
}

pub fn options(doc: &Document, select: NodeId) -> Vec<NodeId> {
    doc.descendants(select).filter(|n| doc.tag(*n) == "option").collect()
}

pub fn selected_option(doc: &Document, select: NodeId) -> Option<NodeId> {
    let options = options(doc, select);
    options.iter().rfind(|o| is_checked(doc, **o)).or(options.first()).copied()
}

pub fn choose_option(doc: &mut Document, select: NodeId, option: NodeId) {
    for o in options(doc, select) {
        doc.checked.insert(o, o == option);
    }
}

/// The control that clicking a `<label>` activates.
pub fn labelled_control(doc: &Document, label: NodeId) -> Option<NodeId> {
    let is_control = |n: &NodeId| control(doc, *n).is_some();
    match doc.attr(label, "for") {
        Some(id) => doc.descendants(ROOT).find(|n| doc.attr(*n, "id") == Some(id)).filter(is_control),
        None => doc.descendants(label).find(is_control),
    }
}

/// The form a control belongs to.
fn owner(doc: &Document, id: NodeId) -> Option<NodeId> {
    match doc.attr(id, "form") {
        Some(form) => doc.descendants(ROOT).find(|n| doc.tag(*n) == "form" && doc.attr(*n, "id") == Some(form)),
        None => doc.ancestors(id).find(|n| doc.tag(*n) == "form"),
    }
}

/// Builds the request for submitting the form that `control` belongs to, where
/// `control` is a submit button or a text field in which Enter was pressed.
pub fn submit(doc: &Document, page: &Url, id: NodeId) -> Option<Request> {
    let form = owner(doc, id)?;
    let controls = doc.descendants(ROOT).filter(|n| control(doc, *n).is_some() && owner(doc, *n) == Some(form));
    let controls: Vec<NodeId> = controls.collect();
    let is_submit = |n: &NodeId| control(doc, *n) == Some(Control::Submit);
    // Enter acts like the form's first submit button.
    let submitter = if is_submit(&id) { Some(id) } else { controls.iter().copied().find(is_submit) };

    let mut pairs = Vec::new();
    for &n in &controls {
        let included = match control(doc, n)? {
            Control::Submit => Some(n) == submitter,
            Control::Button => false,
            Control::Checkbox | Control::Radio => is_checked(doc, n),
            Control::Select => selected_option(doc, n).is_some(),
            _ => true,
        };
        let name = doc.attr(n, "name").unwrap_or_default();
        if !included || name.is_empty() || is_disabled(doc, n) {
            continue;
        }
        let mut value = value(doc, n);
        if value.is_empty() && matches!(control(doc, n), Some(Control::Checkbox | Control::Radio)) {
            value = "on".into();
        }
        pairs.push((name, value));
    }
    let data = form_encode(pairs.iter().map(|(name, value)| (*name, value.as_str())));

    // The button can override the form's attributes.
    let setting = |on_button, on_form| submitter.and_then(|s| doc.attr(s, on_button)).or(doc.attr(form, on_form));
    let mut url = page.join(setting("formaction", "action").unwrap_or_default()).ok()?;
    url.fragment = None;
    if setting("formmethod", "method").is_some_and(|m| m.eq_ignore_ascii_case("post")) {
        return Some(Request { body: Some(data), ..Request::get(url) });
    }
    url.query = Some(data);
    Some(Request::get(url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse;

    fn by_id(doc: &Document, id: &str) -> NodeId {
        doc.descendants(ROOT).find(|n| doc.attr(*n, "id") == Some(id)).unwrap()
    }

    #[test]
    fn submits_successful_controls() {
        let mut doc = parse(
            "<form action='/s?old=1'><input id=q name=q value=a><input name=off type=checkbox>
             <input type=radio name=r value=1 checked><input type=radio name=r value=2 id=r2>
             <select name=l id=l><option>x<option value=en selected>English</select>
             <textarea name=t>\nhi</textarea><input disabled name=d value=d><input value=nameless>
             <button name=b1 value=1>Go</button><button name=b2 value=2 id=b2 formmethod=post>Go</button></form>
             <input name=outside value=1>",
        );
        let page = Url::parse("http://a/b#c").unwrap();
        let (q, r2, select, b2) = (by_id(&doc, "q"), by_id(&doc, "r2"), by_id(&doc, "l"), by_id(&doc, "b2"));
        doc.values.insert(q, "a b".into());
        toggle(&mut doc, r2);
        assert_eq!(submit(&doc, &page, q).unwrap().url.to_string(), "http://a/s?q=a+b&r=2&l=en&t=hi&b1=1");
        let first = options(&doc, select)[0];
        choose_option(&mut doc, select, first);
        let request = submit(&doc, &page, b2).unwrap();
        assert_eq!(request.url.to_string(), "http://a/s?old=1");
        assert_eq!(request.body.unwrap(), "q=a+b&r=2&l=x&t=hi&b2=2");
    }
}
