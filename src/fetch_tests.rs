//! [`fetch_with`] against a local stand-in for the web: an HTTP proxy that
//! answers for every host, so the real addresses (and their redirects) are
//! fetched without leaving this computer. The `#[ignore]` tests ask the real
//! sites.

use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

fn html(head: &str) -> (u16, &'static str, String, Vec<u8>) {
    (200, "text/html; charset=utf-8", String::new(), format!("<!doctype html><html><head>{head}</head><body></body></html>").into_bytes())
}

fn moved(to: &str) -> (u16, &'static str, String, Vec<u8>) {
    (302, "text/html", format!("Location: {to}\r\n"), vec![])
}

/// (status, content type, extra header lines, body) for `host/path`.
fn site(address: &str) -> (u16, &'static str, String, Vec<u8>) {
    let picture = (200, "image/jpeg", String::new(), JPEG.to_vec());
    match address {
        "www.youtube.com/watch?v=M7lc1UVf-VE" | "www.youtube.com/watch?v=M7lc1UVf-VE&feature=youtu.be" => html(concat!(
            r#"<title>Player &amp; API - YouTube</title><meta property="og:image:width" content="1280">"#,
            r#"<meta property="og:title" content="Player &amp; &#39;API&#39;">"#,
            r#"<meta property="og:image" content="http://i.ytimg.com/vi/M7lc1UVf-VE/maxresdefault.jpg">"#
        )),
        "youtu.be/M7lc1UVf-VE" => moved("http://www.youtube.com/watch?v=M7lc1UVf-VE&feature=youtu.be"),
        "i.ytimg.com/vi/M7lc1UVf-VE/maxresdefault.jpg" => picture,
        // No og:title; a protocol-relative thumbnail.
        "www.bilibili.com/video/BV1uv411q7Mv/" => html(concat!(
            "<title data-vue-meta=\"true\">一个视频_哔哩哔哩_bilibili</title>",
            r#"<meta data-vue-meta="true" itemprop="image" content="x"><meta data-vue-meta="true" property="og:image" content="//i1.hdslb.com/bfs/archive/a.jpg@100w_100h.png">"#
        )),
        "i1.hdslb.com/bfs/archive/a.jpg@100w_100h.png" => picture,
        // The real page's `&amp;amp;` in og:image; `<title>` only, with Vimeo's tail.
        "vimeo.com/76979871" => html(concat!(
            "<title>Player on Vimeo</title>",
            r#"<meta property="og:image" content="http://i.vimeocdn.com/video/452001751-d?f=webp&amp;amp;region=us">"#
        )),
        "i.vimeocdn.com/video/452001751-d?f=webp&amp;region=us" => picture,
        "b23.tv/abc" => moved("http://www.bilibili.com/video/BV1uv411q7Mv/"),
        "x.com/SpaceX/status/1" => html(concat!(
            r#"<meta property="og:title" content="SpaceX (@SpaceX) on X"/>"#,
            r#"<meta property="og:description" content="Slow mo video of liftoff from the tower,&#10;with &gt; sixty characters of text to cut"/>"#,
            r#"<meta property="og:image" content="http://pbs.twimg.com/amplify_video_thumb/1/img/t.webp"/>"#
        )),
        "pbs.twimg.com/amplify_video_thumb/1/img/t.webp" => picture,
        "x.com/SpaceX/status/2" => html(concat!(
            r#"<meta property="og:title" content="SpaceX (@SpaceX) on X"/>"#,
            r#"<meta property="og:description" content="Photos"/>"#,
            r#"<meta property="og:image" content="http://pbs.twimg.com/media/p.jpg"/>"#
        )),
        "pbs.twimg.com/media/p.jpg" => picture,
        "t.co/short" => html(r#"<title>x</title><META http-equiv="refresh" content="0;URL=http://x.com/SpaceX/status/1">"#),
        "example.com/post" => html(r#"<title>A post - YouTube fan page</title><meta name="twitter:image" content="img/b.jpg?x=1&amp;y=2">"#),
        "example.com/img/b.jpg?x=1&y=2" => picture,
        "example.com/plain" => html("<title>Just text</title>"),
        "example.com/gone-picture" => html(r#"<meta property="og:image" content="/missing.jpg">"#),
        "www.youtube.com/watch?v=AAAAAAAAAAA" => html("<title> - YouTube</title>"),
        "example.com/pics/cat.jpg?size=2" => picture,
        "example.com/song" => (200, "audio/mpeg", String::new(), b"ID3 a song".to_vec()),
        "example.com/data" => (200, "application/octet-stream", String::new(), vec![0, 1]),
        _ => (404, "text/html", String::new(), vec![]),
    }
}

/// One connection: a `CONNECT` tunnel (what a proxy gets) and the requests in it.
fn serve(stream: TcpStream) -> std::io::Result<()> {
    let mut out = stream.try_clone()?;
    let mut input = BufReader::new(stream);
    loop {
        let (mut first, mut host, mut line) = (String::new(), String::new(), String::new());
        if input.read_line(&mut first)? == 0 {
            return Ok(());
        }
        while input.read_line(&mut line)? > 0 && line != "\r\n" {
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("host") {
                    host = v.trim().trim_end_matches(":80").to_string();
                }
            }
            line.clear();
        }
        if first.starts_with("CONNECT ") {
            out.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
            continue;
        }
        let path = first.split(' ').nth(1).unwrap_or("/");
        let (status, content_type, headers, body) = site(&format!("{host}{path}"));
        write!(out, "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{headers}\r\n", body.len())?;
        out.write_all(&body)?;
    }
}

/// An agent whose every request goes to the stand-in.
fn web() -> ureq::Agent {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            std::thread::spawn(move || serve(s));
        }
    });
    config().proxy(Some(ureq::Proxy::new(&proxy).unwrap())).build().into()
}

fn link(title: &str, thumb: &str, final_url: &str) -> Page {
    Page::Link { title: title.into(), thumb: Some((JPEG.to_vec(), thumb.into())), final_url: final_url.into() }
}

#[test]
fn video_pages_are_links() {
    let a = web();
    let got = |u: &str| fetch_with(&a, u).unwrap();
    let watch = "http://www.youtube.com/watch?v=M7lc1UVf-VE";
    assert_eq!(got(watch), link("Player & 'API'", "maxresdefault.jpg", watch));
    // The address the redirects ended at; an upper-case scheme is stored in lower case.
    assert_eq!(got("HTTP://youtu.be/M7lc1UVf-VE"), link("Player & 'API'", "maxresdefault.jpg", &format!("{watch}&feature=youtu.be")));
    let bv = "http://www.bilibili.com/video/BV1uv411q7Mv/";
    assert_eq!(got("http://b23.tv/abc"), link("一个视频", "a.jpg@100w_100h.png", bv));
    let vimeo = "http://vimeo.com/76979871";
    assert_eq!(got(vimeo), link("Player", "452001751-d", vimeo));
    // An X post with a video; `t.co` sends a browser on with a page.
    let post = "http://x.com/SpaceX/status/1";
    let x = link("@SpaceX: Slow mo video of liftoff from the tower, with > sixty charac", "t.webp", post);
    assert_eq!(got(post), x);
    assert_eq!(got("http://t.co/short"), x);
    // A video page without a thumbnail (and with an empty title) is still a link.
    let bare = "http://www.youtube.com/watch?v=AAAAAAAAAAA";
    assert_eq!(got(bare), Page::Link { title: String::new(), thumb: None, final_url: bare.into() });
}

#[test]
fn other_addresses_are_pictures_and_files() {
    let a = web();
    let got = |u: &str| fetch_with(&a, u);
    // An X post with only photos.
    assert_eq!(got("http://x.com/SpaceX/status/2"), Ok(Page::Image(JPEG.to_vec(), "p.jpg".into(), "@SpaceX: Photos".into())));
    assert_eq!(got("http://example.com/post"), Ok(Page::Image(JPEG.to_vec(), "b.jpg".into(), "A post - YouTube fan page".into())));
    assert_eq!(got("http://example.com/pics/cat.jpg?size=2"), Ok(Page::Media(JPEG.to_vec(), "cat.jpg".into())));
    assert_eq!(got("http://example.com/song"), Ok(Page::Media(b"ID3 a song".to_vec(), "song".into())));
    assert_eq!(got("http://example.com/plain"), Ok(Page::NoImage("Just text".into())));
    assert_eq!(got("http://example.com/gone-picture"), Ok(Page::NoImage(String::new())));
    assert_eq!(got("http://example.com/data"), Err(not_found()));
    assert!(got("http://example.com/404").is_err_and(|e| e != not_found()));
    assert_eq!(got("file:///c:/x.jpg"), Err(tr("웹 주소가 아닙니다").into()));
}

#[test]
fn meta_tags_and_titles() {
    let tags = metas(r#"<metadata name="no" content="x"><meta charset=utf-8><meta content='a > b &amp; &#x41;&bogus;' property="og:title" /><meta name=description content=plain>"#);
    assert_eq!(tags, [("og:title".to_string(), "a > b & A&bogus;".to_string()), ("description".to_string(), "plain".to_string())]);
    assert_eq!(metas(r#"<meta property="og:title" content="unfinished"#), [("og:title".to_string(), "unfinished".to_string())]);
    // Only X's own form of title is rewritten.
    let tags = metas(r#"<meta property="og:title" content="Someone (@else) on X">"#);
    assert_eq!(page_title("", &tags, false), "Someone (@else) on X");
    assert_eq!(page_title("", &tags, true), "@else");
    assert_eq!(page_title(&format!("<title>{}</title>", "가".repeat(300)), &[], false).chars().count(), TITLE_LIMIT);
    assert_eq!(absolute("b.png", "https://ex.com/p/q"), "https://ex.com/p/b.png");
    assert_eq!(absolute("//cdn.ex.com/c.png", "https://ex.com/"), "https://cdn.ex.com/c.png");
    assert_eq!(file_name("https://ex.com/a/b.jpg?z"), "b.jpg");
}

// ---------------------------------------------------------------- public addresses only

#[test]
fn only_public_addresses_pass() {
    let ok = |s: &str| public_ip(s.parse().unwrap());
    for s in [
        "0.0.0.0", "0.1.2.3", "127.0.0.1", "127.255.255.254", "10.0.0.1", "10.255.255.255", "172.16.0.1", "172.31.255.255", "192.168.0.1", "192.168.255.255",
        "169.254.0.1", "169.254.169.254", "100.64.0.1", "100.127.255.255", "224.0.0.1", "239.255.255.250", "240.0.0.1", "255.255.255.255",
        "::", "::1", "::127.0.0.1", "fe80::1", "febf::1", "fec0::1", "fc00::1", "fd12:3456::1", "ff02::1", "64:ff9b:1::1",
        "::ffff:127.0.0.1", "::ffff:10.0.0.1", "::ffff:172.16.0.1", "::ffff:192.168.1.1", "::ffff:169.254.1.1", "::ffff:100.64.0.1", "::ffff:224.0.0.1", "::ffff:0.0.0.0",
        "64:ff9b::7f00:1", "64:ff9b::c0a8:101", "2002:7f00:1::1", "2002:c0a8:101::1",
    ] {
        assert!(!ok(s), "{s} must be refused");
    }
    for s in [
        "1.1.1.1", "8.8.8.8", "93.184.216.34", "9.255.255.255", "11.0.0.1", "100.63.255.255", "100.128.0.1", "169.253.0.1", "172.15.255.255", "172.32.0.1", "192.167.0.1", "192.169.0.1", "223.255.255.254",
        "2606:4700:4700::1111", "2001:4860:4860::8888", "::ffff:8.8.8.8", "64:ff9b::808:808", "2002:808:808::1",
    ] {
        assert!(ok(s), "{s} must pass");
    }
}

/// A local HTTP server answering by path; counts its connections.
fn local_server(answer: impl Fn(&str) -> String + Send + 'static) -> (SocketAddr, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { return };
            seen.fetch_add(1, Ordering::SeqCst);
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match c.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            let req = String::from_utf8_lossy(&req).to_string();
            let _ = c.write_all(answer(req.split(' ').nth(1).unwrap_or("")).as_bytes());
        }
    });
    (addr, hits)
}

fn reply(status: &str, headers: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

#[test]
fn local_addresses_are_not_connected_to() {
    let (addr, hits) = local_server(|_| reply("200 OK", "Content-Type: image/png\r\n", "x"));
    let port = addr.port();
    for host in ["127.0.0.1", "localhost", "[::1]", "[::ffff:127.0.0.1]", "0.0.0.0", "2130706433"] {
        let url = format!("http://{host}:{port}/a.png");
        let e = fetch_page(&url).unwrap_err();
        // A system that does not read the decimal form fails to resolve it: fine too.
        assert!(e == blocked_message() || host == "2130706433", "{url}: {e}");
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[test]
fn redirects_and_preview_images_are_checked_too() {
    let (inner, inner_hits) = local_server(|_| reply("200 OK", "Content-Type: image/png\r\n", "x"));
    let (outer, _) = local_server(move |path| match path {
        "/pic.png" => reply("200 OK", "Content-Type: image/png\r\n", "x"),
        "/moved" => reply("302 Found", "Location: /pic.png\r\n", ""),
        "/inward" => reply("302 Found", &format!("Location: http://{inner}/a.png\r\n"), ""),
        "/by-name" => reply("307 Temporary Redirect", &format!("Location: http://localhost:{}/a.png\r\n", inner.port()), ""),
        "/page" => reply("200 OK", "Content-Type: text/html\r\n", &format!("<meta property=\"og:image\" content=\"http://{inner}/a.png\">")),
        _ => reply("404 Not Found", "", ""),
    });
    // `outer` stands for a public site; only it is let through.
    let a = agent(Some(outer));
    assert!(fetch_with(&a, &format!("http://{outer}/moved")).is_ok());
    for path in ["/inward", "/by-name", "/page"] {
        assert_eq!(fetch_with(&a, &format!("http://{outer}{path}")).unwrap_err(), blocked_message(), "{path}");
    }
    assert_eq!(inner_hits.load(Ordering::SeqCst), 0);
}

/// A page is read only as far as it is looked at; a media file whole.
#[test]
fn pages_are_read_only_as_far_as_they_are_looked_at() {
    let big = |head: &[u8]| { let mut v = head.to_vec(); v.resize(HTML_LIMIT + 1000, b'a'); v };
    let page = big(b"<!doctype html>");
    assert_eq!(read_body(&page[..], "text/html").unwrap().len(), HTML_LIMIT);
    assert_eq!(read_body(&page[..], "application/pdf").unwrap().len(), HTML_LIMIT);
    let video = big(b"....");
    assert_eq!(read_body(&video[..], "video/mp4").unwrap().len(), HTML_LIMIT + 1000);
    // A picture is known by its bytes too, whatever the server calls it.
    let jpeg = big(JPEG);
    assert_eq!(read_body(&jpeg[..], "text/html").unwrap().len(), HTML_LIMIT + 1000);
    // A PDF is read whole too, whatever the server calls it.
    let pdf = big(b"%PDF-1.7");
    for ct in ["application/pdf", "application/x-pdf", "application/octet-stream", ""] {
        assert_eq!(read_body(&pdf[..], ct).unwrap().len(), HTML_LIMIT + 1000, "{ct}");
    }
    assert_eq!(read_body(&pdf[..], "text/html").unwrap().len(), HTML_LIMIT);
    assert_eq!(read_body(&b"<p>small"[..], "text/html").unwrap(), b"<p>small");
}

#[test]
fn pdf_answers_are_files() {
    const DOC: &str = "%PDF-1.4\n1 0 obj\n<<>>\nendobj\n%%EOF\n";
    let big = format!("%PDF-1.7\n{}", "a".repeat(HTML_LIMIT + 1000));
    let big_len = big.len();
    let (addr, _) = local_server(move |path| match path {
        "/paper.pdf" => reply("200 OK", "Content-Type: application/pdf\r\n", DOC),
        "/octet" => reply("200 OK", "Content-Type: application/octet-stream\r\n", DOC),
        "/blank-type" => reply("200 OK", "", DOC),
        "/big.pdf" => reply("200 OK", "Content-Type: application/pdf\r\n", &big),
        "/fake.pdf" => reply("200 OK", "Content-Type: application/pdf\r\n", "<!doctype html><title>bot check</title>"),
        "/star" => reply(
            "200 OK",
            "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"fallback.pdf\"; filename*=UTF-8''%EC%97%85%EB%AC%B4%20%EB%AC%B8%EC%84%9C.pdf\r\n",
            DOC,
        ),
        "/plain" => reply("200 OK", "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"report final.pdf\"\r\n", DOC),
        "/noext" => reply("200 OK", "Content-Type: application/x-pdf\r\nContent-Disposition: inline; filename=paper\r\n", DOC),
        "/pdfs/1706.03762" => reply("200 OK", "Content-Type: application/pdf\r\n", DOC),
        "/moved" => reply("302 Found", "Location: /redirected.pdf\r\n", ""),
        "/redirected.pdf" => reply("200 OK", "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=redirected.pdf\r\n", "%PDF-1.4\nmoved\n"),
        _ => reply("404 Not Found", "", ""),
    });
    let a = agent(Some(addr));
    let got = |path: &str| fetch_with(&a, &format!("http://{addr}{path}"));
    let doc = DOC.as_bytes().to_vec();
    assert_eq!(got("/paper.pdf"), Ok(Page::Media(doc.clone(), "paper.pdf".into())));
    assert_eq!(got("/octet"), Ok(Page::Media(doc.clone(), "octet.pdf".into())));
    assert_eq!(got("/blank-type"), Ok(Page::Media(doc.clone(), "blank-type.pdf".into())));
    match got("/big.pdf").unwrap() {
        Page::Media(bytes, name) => {
            assert_eq!((bytes.len(), name.as_str()), (big_len, "big.pdf"));
            assert!(bytes.starts_with(b"%PDF-1.7"));
        }
        other => panic!("not a file: {other:?}"),
    }
    // A bot-check page named as a PDF is not one.
    assert_eq!(got("/fake.pdf"), Err(not_found()));
    assert_eq!(got("/star"), Ok(Page::Media(doc.clone(), "업무 문서.pdf".into())));
    assert_eq!(got("/plain"), Ok(Page::Media(doc.clone(), "report final.pdf".into())));
    assert_eq!(got("/noext"), Ok(Page::Media(doc.clone(), "paper.pdf".into())));
    assert_eq!(got("/pdfs/1706.03762"), Ok(Page::Media(doc, "1706.03762.pdf".into())));
    assert_eq!(got("/moved"), Ok(Page::Media(b"%PDF-1.4\nmoved\n".to_vec(), "redirected.pdf".into())));
}

#[test]
fn pdf_needs_the_marker_near_the_start() {
    assert!(is_pdf("application/pdf", b"%PDF-1.7\n"));
    assert!(is_pdf("application/pdf; x=y", b"junk\n%PDF-1.4"));
    assert!(is_pdf("application/octet-stream", b"%PDF-1.4"));
    assert!(is_pdf("", b"%PDF-1.4"));
    assert!(!is_pdf("application/pdf", b"<!doctype html>"));
    assert!(!is_pdf("text/html", b"%PDF-1.4"));
    let mut late = vec![b'x'; PDF_HEAD];
    late.extend_from_slice(b"%PDF-1.4");
    assert!(!is_pdf("application/pdf", &late));
}

/// The real sites: `cargo test -p gleanash --lib fetch::tests::real_sites -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_pdf() {
    let page = fetch_page("https://arxiv.org/pdf/1706.03762").expect("fetched");
    match page {
        Page::Media(bytes, name) => {
            assert!(bytes.starts_with(b"%PDF-"), "not a PDF: {name}");
            assert!(name.ends_with(".pdf"), "{name}");
            assert!(bytes.len() > 100_000, "{name}: {} bytes", bytes.len());
            println!("{name}\n  PDF {} bytes", bytes.len());
        }
        other => panic!("not a file: {}", other.title()),
    }
}

/// The real sites: `cargo test -p gleanash --lib fetch::tests::real_sites -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_sites() {
    let mut failed = vec![];
    for (url, video) in [
        ("https://www.youtube.com/watch?v=M7lc1UVf-VE", true),
        ("https://youtu.be/M7lc1UVf-VE", true),
        ("https://www.bilibili.com/video/BV1uv411q7Mv", true),
        ("https://vimeo.com/76979871", true),
        ("https://x.com/SpaceX/status/1649172873494556679", true),
        ("https://x.com/SpaceX/status/1960812698037518540", false),
        ("https://t.co/tbf1aAKsgD", true), // a short link to the post with the video
    ] {
        match fetch_page(url) {
            Ok(Page::Link { title, thumb, final_url }) => {
                let size = thumb.as_ref().and_then(|(b, _)| crate::backend::make_preview(b)).map(|p| (p.1, p.2));
                println!("{url}\n  Link {title:?} {size:?} {final_url}");
                if !video || title.is_empty() || size.is_none() {
                    failed.push(url);
                }
            }
            Ok(Page::Image(b, name, title)) => {
                let size = crate::backend::make_preview(&b).map(|p| (p.1, p.2));
                println!("{url}\n  Image {title:?} {name} {size:?}");
                if video || size.is_none() {
                    failed.push(url);
                }
            }
            other => {
                println!("{url}\n  {:?}", other.map(|_| "a file or a page without a picture"));
                failed.push(url);
            }
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}
