use pulldown_cmark::{html, Options, Parser};

/// Convertit du Markdown en HTML ActivityPub.
pub fn to_html(source: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);
    let parser = Parser::new_ext(source, options);
    let mut output = String::new();
    html::push_html(&mut output, parser);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_basic_markdown() {
        let html = to_html("Bonjour **tout le monde**\n\n- un\n- deux");
        assert!(html.contains("<strong>tout le monde</strong>"));
        assert!(html.contains("<ul>"));
        assert!(html.contains("<li>un</li>"));
    }

    #[test]
    fn leaves_plain_text_visible() {
        assert!(to_html("Bonjour").contains("Bonjour"));
    }
}
