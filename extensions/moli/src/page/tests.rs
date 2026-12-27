use super::*;

fn rendered(title: &str, html: &str) -> Rendered {
    Rendered {
        url: "https://ducks.example/molting".into(),
        title: title.into(),
        html: html.into(),
    }
}

#[test]
fn a_page_is_read_as_its_main_content_in_markdown() {
    let page = rendered("Molting in ducks", include_str!("../tests/article.html"));
    let (title, text) = read(&page).unwrap();
    assert_eq!(title, "Molting in ducks");
    assert_eq!(
        text,
        "Ducks replace their feathers in late summer. During the molt a duck cannot fly for about a month, and it keeps to the reeds where it is hard to see.\n\n\
         ## Why they molt\n\n\
         Feathers wear out. A year of flying, swimming and preening leaves them frayed, and a frayed feather keeps out neither water nor cold. So the duck grows a whole new set, [one feather at a time](https://ducks.example/feathers).\n\n\
         - Drakes molt first.\n\
         - Hens molt after the ducklings can fly.\n\n\
         The new feathers come in over about four weeks."
    );
}

#[test]
fn a_page_too_small_to_have_a_main_part_is_read_whole() {
    let page = rendered(
        "",
        "<html><body><pre>plain words here\n</pre></body></html>",
    );
    let (title, text) = read(&page).unwrap();
    assert_eq!(title, "https://ducks.example/molting");
    assert_eq!(text, "```\nplain words here\n```");
}

#[test]
fn a_long_page_gets_one_file_per_address() {
    let path = path("https://ducks.example/molting?page=2");
    assert!(path.starts_with("web/ducks.example-") && path.ends_with(".md"));
    assert_eq!(path, super::path("https://ducks.example/molting?page=2"));
    assert_ne!(path, super::path("https://ducks.example/molting?page=3"));
}
