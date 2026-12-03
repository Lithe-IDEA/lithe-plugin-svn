//! A small XML reader for the documents `svn --xml` writes: elements,
//! attributes, text, character references, CDATA, comments and the XML
//! declaration. It does not validate against a DTD and rejects documents it
//! cannot read completely, such as the partial output svn leaves when a
//! command fails midway.

use std::collections::BTreeMap;

/// One element: its name, attributes, child elements, and direct text.
#[derive(Debug, Default)]
pub struct Element {
    pub name: String,
    pub attributes: BTreeMap<String, String>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    /// The first child element named `name`.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|element| element.name == name)
    }

    /// Every child element named `name`, in document order.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children
            .iter()
            .filter(move |element| element.name == name)
    }

    /// Text of the first child element named `name`.
    pub fn text_of(&self, name: &str) -> Option<&str> {
        self.child(name).map(|element| element.text.as_str())
    }

    /// The attribute `name`.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).map(String::as_str)
    }
}

/// Replaces character and the five predefined entity references.
fn decode(text: &str) -> Result<String, String> {
    if !text.contains('&') {
        return Ok(text.to_owned());
    }
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after
            .find(';')
            .ok_or_else(|| "An XML entity reference is not closed.".to_owned())?;
        let body = &after[..end];
        let character = if let Some(hex) = body.strip_prefix("#x") {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(decimal) = body.strip_prefix('#') {
            decimal.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match body {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => None,
            }
        };
        result.push(character.ok_or_else(|| format!("Unknown XML entity &{body};."))?);
        rest = &after[end + 1..];
    }
    result.push_str(rest);
    Ok(result)
}

/// Index of the `>` that ends the tag starting at `start`, skipping quoted values.
fn tag_end(source: &str, start: usize) -> Result<usize, String> {
    let mut quote = None;
    for (offset, character) in source[start..].char_indices() {
        match quote {
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '>' => return Ok(start + offset),
            None => {}
        }
    }
    Err("An XML tag is not closed.".to_owned())
}

/// The element a start tag's body (between `<` and `>`) opens.
fn parse_tag(body: &str) -> Result<Element, String> {
    let name_end = body
        .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .unwrap_or(body.len());
    if name_end == 0 {
        return Err("An XML tag has no name.".to_owned());
    }
    let mut element = Element {
        name: body[..name_end].to_owned(),
        ..Element::default()
    };
    let mut rest = body[name_end..].trim_start();
    while !rest.is_empty() {
        let equals = match rest.find('=') {
            Some(index) => index,
            None => break,
        };
        let name = rest[..equals].trim();
        let value = rest[equals + 1..].trim_start();
        let quote = value
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'')
            .ok_or_else(|| "An XML attribute value is not quoted.".to_owned())?;
        let close = value[1..]
            .find(quote)
            .ok_or_else(|| "An XML attribute value is not closed.".to_owned())?;
        element
            .attributes
            .insert(name.to_owned(), decode(&value[1..1 + close])?);
        rest = value[close + 2..].trim_start();
    }
    Ok(element)
}

/// Parses a complete document and returns its root element.
pub fn parse(source: &str) -> Result<Element, String> {
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;
    let mut index = 0;

    fn append_text(stack: &mut [Element], text: &str) -> Result<(), String> {
        match stack.last_mut() {
            Some(element) => element.text.push_str(&decode(text)?),
            None if !text.trim().is_empty() => {
                return Err("Text outside the XML root element.".to_owned())
            }
            None => {}
        }
        Ok(())
    }

    fn close(
        stack: &mut [Element],
        root: &mut Option<Element>,
        element: Element,
    ) -> Result<(), String> {
        match stack.last_mut() {
            Some(parent) => parent.children.push(element),
            None if root.is_none() => *root = Some(element),
            None => return Err("An XML document has more than one root element.".to_owned()),
        }
        Ok(())
    }

    while index < source.len() {
        let Some(offset) = source[index..].find('<') else {
            append_text(&mut stack, &source[index..])?;
            break;
        };
        let open = index + offset;
        if open > index {
            append_text(&mut stack, &source[index..open])?;
        }
        let rest = &source[open..];
        if rest.starts_with("<?") {
            let end = rest
                .find("?>")
                .ok_or_else(|| "An XML declaration is not closed.".to_owned())?;
            index = open + end + 2;
        } else if rest.starts_with("<!--") {
            let end = rest
                .find("-->")
                .ok_or_else(|| "An XML comment is not closed.".to_owned())?;
            index = open + end + 3;
        } else if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>");
            let (Some(end), Some(element)) = (end, stack.last_mut()) else {
                return Err("A CDATA section is not closed.".to_owned());
            };
            element.text.push_str(&rest[9..end]);
            index = open + end + 3;
        } else if rest.starts_with("</") {
            let end = tag_end(source, open)?;
            let name = source[open + 2..end].trim();
            let element = stack
                .pop()
                .filter(|element| element.name == name)
                .ok_or_else(|| format!("Unexpected closing tag </{name}>."))?;
            close(&mut stack, &mut root, element)?;
            index = end + 1;
        } else {
            let end = tag_end(source, open)?;
            let self_closing = source[..end].ends_with('/');
            let body_end = if self_closing { end - 1 } else { end };
            let element = parse_tag(&source[open + 1..body_end])?;
            if stack.is_empty() && root.is_some() {
                return Err("An XML document has more than one root element.".to_owned());
            }
            if self_closing {
                close(&mut stack, &mut root, element)?;
            } else {
                stack.push(element);
            }
            index = end + 1;
        }
    }
    if let Some(open) = stack.last() {
        return Err(format!("The XML element <{}> is not closed.", open.name));
    }
    root.ok_or_else(|| "The XML document is empty.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_elements_attributes_text_and_references() {
        let root = parse(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- c --><log>\n<logentry revision='4' a=\"x &amp; y\">\
             <msg>one &lt;two&gt; &#x4e2d;&#25991;</msg><b/><![CDATA[<raw>]]></logentry></log>",
        )
        .unwrap();
        assert_eq!(root.name, "log");
        let entry = root.child("logentry").unwrap();
        assert_eq!(entry.attribute("revision"), Some("4"));
        assert_eq!(entry.attribute("a"), Some("x & y"));
        assert_eq!(entry.text_of("msg"), Some("one <two> 中文"));
        assert!(entry.child("b").is_some());
        assert_eq!(entry.text, "<raw>");
        assert_eq!(root.all("logentry").count(), 1);
    }

    #[test]
    fn rejects_documents_it_cannot_read_completely() {
        for source in [
            "",
            "<log><logentry>",
            "<log></entry>",
            "<a/><b/>",
            "text<a/>",
            "<a>&bogus;</a>",
            "<a x=\"1></a>",
            "<a><![CDATA[x</a>",
        ] {
            assert!(parse(source).is_err(), "{source:?}");
        }
    }
}
