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

type Answer = Arc<dyn Fn(&str, &[(String, String)]) -> (u16, &'static str, String, Vec<u8>) + Send + Sync>;

/// One request the local stand-in saw.
#[derive(Clone, Debug)]
struct Seen {
    address: String,
    headers: Vec<(String, String)>,
}

/// (status, content type, extra header lines, body) for `host/path`.
fn site(address: &str, _headers: &[(String, String)]) -> (u16, &'static str, String, Vec<u8>) {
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
/// `https` connections are refused at once, so an `http://` fallback is taken.
fn serve_conn(stream: TcpStream, answer: Answer, seen: Option<Arc<std::sync::Mutex<Vec<Seen>>>>) -> std::io::Result<()> {
    let mut out = stream.try_clone()?;
    let mut input = BufReader::new(stream);
    loop {
        let (mut first, mut host, mut line) = (String::new(), String::new(), String::new());
        if input.read_line(&mut first)? == 0 {
            return Ok(());
        }
        let mut headers: Vec<(String, String)> = Vec::new();
        while input.read_line(&mut line)? > 0 && line != "\r\n" {
            if let Some((k, v)) = line.split_once(':') {
                let k = k.trim().to_ascii_lowercase();
                let v = v.trim().to_string();
                if k == "host" {
                    host = v.trim_end_matches(":80").to_string();
                }
                headers.push((k, v));
            }
            line.clear();
        }
        if first.starts_with("CONNECT ") {
            let target = first.split(' ').nth(1).unwrap_or("");
            // A tunnel to an https port is refused at once: the stand-in
            // speaks plain HTTP only, so the http:// fallback gets its turn.
            if target.ends_with(":443") {
                if let Some(seen) = &seen {
                    seen.lock().unwrap().push(Seen { address: format!("CONNECT {target}"), headers });
                }
                out.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")?;
                return Ok(());
            }
            out.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
            continue;
        }
        let path = first.split(' ').nth(1).unwrap_or("/");
        let address = if path.starts_with("http://") || path.starts_with("https://") {
            path.split_once("://").map(|(_, r)| r).unwrap_or(path).to_string()
        } else {
            format!("{host}{path}")
        };
        if let Some(seen) = &seen {
            seen.lock().unwrap().push(Seen { address: address.clone(), headers: headers.clone() });
        }
        let (status, content_type, extra, body) = answer(&address, &headers);
        write!(out, "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{extra}\r\n", body.len())?;
        out.write_all(&body)?;
    }
}

/// An agent whose every request goes to a local stand-in, recording what it saw.
fn web_rec(answer: impl Fn(&str, &[(String, String)]) -> (u16, &'static str, String, Vec<u8>) + Send + Sync + 'static) -> (ureq::Agent, Arc<std::sync::Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let answer: Answer = Arc::new(answer);
    let record = seen.clone();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let answer = answer.clone();
            let record = record.clone();
            std::thread::spawn(move || {
                let _ = serve_conn(s, answer, Some(record));
            });
        }
    });
    let agent = config().proxy(Some(ureq::Proxy::new(&proxy).unwrap())).build().into();
    (agent, seen)
}

/// An agent whose every request goes to the stand-in.
fn web() -> ureq::Agent {
    let (agent, _) = web_rec(|address, headers| site(address, headers));
    agent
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

/// X's page without tags: the post's preview comes from its own address.
#[test]
fn x_posts_without_tags_are_links_with_x_s_preview() {
    let (a, seen) = web_rec(|address, headers| match address {
        "x.com/Someone/status/31/video/1?s=09" | "x.com/i/status/31" | "x.com/Someone/status/32" => html("<title>X</title>"),
        "x.com/Someone/status/33" => html("<title>X</title>"),
        "jf.x.com/images/media-preview/31" => (200, "image/png", String::new(), JPEG.to_vec()),
        "jf.x.com/images/media-preview/33" => (200, "text/html", String::new(), b"<p>not a picture".to_vec()),
        _ => site(address, headers),
    });
    let endpoints = Endpoints { x_preview: "http://jf.x.com/images/media-preview/", ..Default::default() };
    let got = |u: &str| fetch_with_in(&a, u, &mut Limiter::none(), &endpoints, None).unwrap();
    let post = "http://x.com/Someone/status/31/video/1?s=09";
    assert_eq!(got(post), link("@Someone", "31", post));
    // The address names no author.
    assert_eq!(got("http://x.com/i/status/31"), link("", "31", "http://x.com/i/status/31"));
    // Only text, or gone; and an answer that is not a picture.
    assert_eq!(got("http://x.com/Someone/status/32"), Page::NoImage("@Someone".into()));
    assert_eq!(got("http://x.com/Someone/status/33"), Page::NoImage("@Someone".into()));
    // The preview never stands in for an original; another site's thumbnail still may.
    assert_eq!(got(post).picture(), None);
    assert!(got("http://www.youtube.com/watch?v=M7lc1UVf-VE").picture().is_some());
    // A page with tags is not asked about again.
    seen.lock().unwrap().clear();
    assert!(matches!(got("http://x.com/SpaceX/status/2"), Page::Image(..)));
    assert!(!seen.lock().unwrap().iter().any(|s| s.address.starts_with("jf.x.com")));
}

/// One round of the background fill: posts without a picture do not keep the others from
/// theirs, but a host that refuses is left alone.
#[test]
fn x_posts_without_a_preview_do_not_stop_the_round() {
    let (a, seen) = web_rec(|address, _| match address {
        "jf.x.com/images/media-preview/31" => (200, "image/png", String::new(), JPEG.to_vec()),
        _ if address.starts_with("jf.x.com/images/media-preview/4") => (404, "text/html", String::new(), vec![]),
        _ if address.starts_with("jf.x.com/images/media-preview/5") => (429, "text/html", String::new(), vec![]),
        _ => html("<title>X</title>"),
    });
    let endpoints = Endpoints { x_preview: "http://jf.x.com/images/media-preview/", ..Default::default() };
    let mut round = Limiter::none();
    let mut got = |id: u32| fetch_with_in(&a, &format!("http://x.com/Someone/status/{id}"), &mut round, &endpoints, None);
    for id in 40..47 {
        assert_eq!(got(id), Ok(Page::NoImage("@Someone".into())), "{id}");
    }
    let with_picture = Ok(link("@Someone", "31", "http://x.com/Someone/status/31"));
    assert_eq!(got(31), with_picture);
    // Refused: a failure (the address is kept), and after five in a row nothing more is asked.
    for id in 50..57 {
        assert!(got(id).is_err(), "{id}");
    }
    assert!(got(31).is_err());
    let asked = |p: &str| seen.lock().unwrap().iter().filter(|s| s.address.starts_with(p)).count();
    assert_eq!(asked("jf.x.com/images/media-preview/5"), 5);
    assert_eq!(asked("jf.x.com/images/media-preview/31"), 1);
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
    let pdf = |path: &str| match got(path) {
        Ok(Page::Paper { pdf: Some((bytes, name)), .. }) => (bytes, name),
        other => panic!("{path}: not a PDF file: {other:?}"),
    };
    let doc = DOC.as_bytes().to_vec();
    for (path, want_name) in [
        ("/paper.pdf", "paper.pdf"),
        ("/octet", "octet.pdf"),
        ("/blank-type", "blank-type.pdf"),
    ] {
        let (bytes, name) = pdf(path);
        assert_eq!((bytes, name.as_str()), (doc.clone(), want_name), "{path}");
    }
    match pdf("/big.pdf") {
        (bytes, name) => {
            assert_eq!((bytes.len(), name.as_str()), (big_len, "big.pdf"));
            assert!(bytes.starts_with(b"%PDF-1.7"));
        }
    }
    // A bot-check page named as a PDF is not one.
    assert_eq!(got("/fake.pdf"), Err(not_found()));
    assert_eq!(pdf("/star"), (doc.clone(), "업무 문서.pdf".into()));
    assert_eq!(pdf("/plain"), (doc.clone(), "report final.pdf".into()));
    assert_eq!(pdf("/noext"), (doc.clone(), "paper.pdf".into()));
    assert_eq!(pdf("/pdfs/1706.03762"), (doc, "1706.03762.pdf".into()));
    assert_eq!(pdf("/moved"), (b"%PDF-1.4\nmoved\n".to_vec(), "redirected.pdf".into()));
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

// ---------------------------------------------------------------- paper links

const CSL_ACCEPT: &str = "application/vnd.citationstyles.csl+json";

fn paper_endpoints() -> crate::paper::Endpoints {
    crate::paper::Endpoints { doi: "http://doi.org/", openalex: "http://api.openalex.org/", ..Default::default() }
}

fn paper_fetch_lim(agent: &ureq::Agent, url: &str, limiter: &mut crate::paper::Limiter) -> Result<Page, String> {
    fetch_with_in(agent, url, limiter, &paper_endpoints(), None)
}

fn paper_fetch_gated(agent: &ureq::Agent, url: &str, gate: &crate::paper::PdfGate<'_>) -> Result<Page, String> {
    fetch_with_in(agent, url, &mut crate::paper::Limiter::none(), &paper_endpoints(), Some(gate))
}

fn paper_fetch(agent: &ureq::Agent, url: &str) -> Result<Page, String> {
    paper_fetch_lim(agent, url, &mut crate::paper::Limiter::none())
}

fn seen_header(seen: &[Seen], address: &str, name: &str) -> Option<String> {
    seen.iter()
        .rev()
        .find(|s| s.address == address)?
        .headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
}

#[test]
fn arxiv_abs_page_is_a_paper_not_the_logo() {
    let doc = b"%PDF-1.5 arxiv".to_vec();
    let doc2 = doc.clone();
    let (a, seen) = web_rec(move |address, _| match address {
        "arxiv.org/abs/1706.03762" => html(concat!(
            r#"<meta name="citation_title" content="Attention Is All You Need">"#,
            r#"<meta name="citation_author" content="Vaswani, Ashish">"#,
            r#"<meta name="citation_author" content="Shazeer, Noam">"#,
            r#"<meta name="citation_date" content="2017/06/12">"#,
            r#"<meta name="citation_pdf_url" content="http://arxiv.org/pdf/1706.03762">"#,
            r#"<meta name="citation_arxiv_id" content="1706.03762">"#,
            r#"<meta property="og:image" content="http://arxiv.org/static/arxiv-logo-fb.png">"#
        )),
        "arxiv.org/pdf/1706.03762" => (200, "application/pdf", String::new(), doc2.clone()),
        _ => (404, "text/html", String::new(), vec![]),
    });
    let page = paper_fetch(&a, "http://arxiv.org/abs/1706.03762").expect("fetched");
    match page {
        Page::Paper { pdf: Some((bytes, name)), cite, page_url } => {
            assert_eq!(bytes, doc);
            assert_eq!(name, "1706.03762.pdf");
            assert_eq!(cite.title, "Attention Is All You Need");
            assert_eq!(cite.author.len(), 2);
            assert_eq!((cite.author[0].family.as_str(), cite.author[0].given.as_str()), ("Vaswani", "Ashish"));
            assert_eq!(cite.issued, "2017-06-12");
            assert_eq!(cite.arxiv, "1706.03762");
            assert_eq!(cite.src, "arxiv");
            assert_eq!(cite.pdf, "http://arxiv.org/pdf/1706.03762");
            assert_eq!(page_url, "http://arxiv.org/abs/1706.03762");
        }
        other => panic!("not a paper: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    assert!(!seen.iter().any(|s| s.address.contains("logo")), "the logo must not be fetched: {seen:?}");
    // The http PDF address is tried as https first, then as given.
    let first_pdf = seen.iter().position(|s| s.address == "CONNECT arxiv.org:443");
    let http_pdf = seen.iter().position(|s| s.address == "arxiv.org/pdf/1706.03762");
    assert!(first_pdf.is_some() && http_pdf.is_some(), "{seen:?}");
    assert!(first_pdf.unwrap() < http_pdf.unwrap());
    assert_eq!(seen_header(&seen, "arxiv.org/pdf/1706.03762", "referer").as_deref(), Some("http://arxiv.org/abs/1706.03762"));
}

#[test]
fn acl_page_gets_doi_metadata_and_its_pdf() {
    let csl = r#"{
        "type": "paper-conference",
        "title": "BERT: Pre-training of Deep Bidirectional Transformers",
        "author": [{"family": "Devlin", "given": "Jacob"}],
        "issued": {"date-parts": [[2019, 6]]},
        "container-title": "NAACL-HLT",
        "page": "4171-4186",
        "publisher": "ACL",
        "DOI": "10.18653/v1/N19-1423"
    }"#;
    let doc = b"%PDF-1.4 acl".to_vec();
    let doc2 = doc.clone();
    let (a, seen) = web_rec(move |address, headers| {
        let accept = headers.iter().find(|(k, _)| k == "accept").map(|(_, v)| v.as_str()).unwrap_or("");
        match address {
            "doi.org/10.18653/v1/n19-1423" if accept == CSL_ACCEPT => {
                (200, "application/vnd.citationstyles.csl+json", String::new(), csl.as_bytes().to_vec())
            }
            "aclanthology.org/N19-1423/" => html(concat!(
                r#"<meta name="citation_title" content="BERT: Pre-training of Deep Bidirectional Transformers">"#,
                r#"<meta name="citation_author" content="Devlin, Jacob">"#,
                r#"<meta name="citation_author" content="Chang, Ming-Wei">"#,
                r#"<meta name="citation_publication_date" content="2019/07">"#,
                r#"<meta name="citation_conference_title" content="NAACL-HLT">"#,
                r#"<meta name="citation_firstpage" content="4171"><meta name="citation_lastpage" content="4186">"#,
                r#"<meta name="citation_doi" content="10.18653/v1/N19-1423">"#,
                r#"<meta name="citation_abstract" content="We introduce BERT.">"#,
                r#"<meta name="citation_pdf_url" content="http://aclanthology.org/N19-1423.pdf">"#
            )),
            "aclanthology.org/N19-1423.pdf" => (200, "application/pdf", String::new(), doc2.clone()),
            _ => (404, "text/html", String::new(), vec![]),
        }
    });
    let page = paper_fetch(&a, "http://aclanthology.org/N19-1423/").expect("fetched");
    match page {
        Page::Paper { pdf: Some((bytes, name)), cite, page_url } => {
            assert_eq!(bytes, doc);
            assert_eq!(name, "N19-1423.pdf");
            assert_eq!(cite.title, "BERT: Pre-training of Deep Bidirectional Transformers");
            assert_eq!(
                cite.author,
                vec![gleanash_core::cite::Name { family: "Devlin".into(), given: "Jacob".into(), literal: String::new() }],
                "the DOI response's authors win over the page's"
            );
            assert_eq!(cite.issued, "2019-06");
            assert_eq!(cite.container, "NAACL-HLT");
            assert_eq!(cite.page, "4171-4186");
            assert_eq!(cite.publisher, "ACL");
            assert_eq!(cite.doi, "10.18653/v1/n19-1423");
            assert_eq!(cite.r#abstract, "We introduce BERT.", "the empty abstract is filled from the page");
            assert_eq!(cite.src, "doi");
            assert_eq!(cite.pdf, "http://aclanthology.org/N19-1423.pdf");
            assert_eq!(page_url, "http://aclanthology.org/N19-1423/");
        }
        other => panic!("not a paper: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen_header(&seen, "doi.org/10.18653/v1/n19-1423", "accept").as_deref(),
        Some(CSL_ACCEPT),
        "the DOI request asks for CSL-JSON"
    );
    assert_eq!(
        seen_header(&seen, "aclanthology.org/N19-1423.pdf", "referer").as_deref(),
        Some("http://aclanthology.org/N19-1423/"),
        "the information page is the Referer"
    );
}

#[test]
fn pmlr_page_falls_back_to_its_http_pdf_address() {
    let doc = b"%PDF-1.7 pmlr".to_vec();
    let doc2 = doc.clone();
    let (a, seen) = web_rec(move |address, _| match address {
        "proceedings.mlr.press/v139/radford21a.html" => html(concat!(
            r#"<meta name="citation_title" content="Learning Transferable Visual Models">"#,
            r#"<meta name="citation_author" content="Radford, Alec">"#,
            r#"<meta name="citation_publication_date" content="2021/07/01">"#,
            r#"<meta name="citation_conference_title" content="ICML">"#,
            r#"<meta name="citation_pdf_url" content="http://proceedings.mlr.press/v139/radford21a/radford21a.pdf">"#,
            r#"<meta property="og:image" content="http://proceedings.mlr.press/logo.png">"#
        )),
        "proceedings.mlr.press/v139/radford21a/radford21a.pdf" => (200, "application/pdf", String::new(), doc2.clone()),
        _ => (404, "text/html", String::new(), vec![]),
    });
    let page = paper_fetch(&a, "http://proceedings.mlr.press/v139/radford21a.html").expect("fetched");
    match page {
        Page::Paper { pdf: Some((bytes, name)), cite, .. } => {
            assert_eq!(bytes, doc);
            assert_eq!(name, "radford21a.pdf");
            assert_eq!(cite.r#type, "paper-conference");
            assert_eq!(cite.title, "Learning Transferable Visual Models");
            assert_eq!(cite.container, "ICML");
            assert_eq!(cite.issued, "2021-07-01");
            assert_eq!(cite.src, "page");
            assert_eq!(cite.pdf, "http://proceedings.mlr.press/v139/radford21a/radford21a.pdf");
        }
        other => panic!("not a paper: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    assert!(
        seen.iter().any(|s| s.address == "CONNECT proceedings.mlr.press:443"),
        "the https address is tried first: {seen:?}"
    );
    assert_eq!(
        seen_header(&seen, "proceedings.mlr.press/v139/radford21a/radford21a.pdf", "referer").as_deref(),
        Some("http://proceedings.mlr.press/v139/radford21a.html")
    );
}

#[test]
fn bot_check_page_still_gives_the_paper_from_its_doi() {
    let csl = r#"{
        "type": "journal-article",
        "title": "A Nature Paper",
        "author": [{"family": "Curie", "given": "Marie"}],
        "issued": {"date-parts": [[2020]]},
        "container-title": "Nature",
        "DOI": "10.1038/s41586-020-0001-1"
    }"#;
    let (a, seen) = web_rec(move |address, headers| {
        let accept = headers.iter().find(|(k, _)| k == "accept").map(|(_, v)| v.as_str()).unwrap_or("");
        match address {
            "doi.org/10.1038/s41586-020-0001-1" if accept == CSL_ACCEPT => {
                (200, "application/vnd.citationstyles.csl+json", String::new(), csl.as_bytes().to_vec())
            }
            "doi.org/10.1038/s41586-020-0001-1" => html(
                r#"<title>Just a moment...</title><meta name="robots" content="noindex"><script src="/_fs-ch-1234/script.js"></script>"#,
            ),
            _ => (404, "text/html", String::new(), vec![]),
        }
    });
    let page = paper_fetch(&a, "http://doi.org/10.1038/s41586-020-0001-1").expect("fetched");
    match page {
        Page::Paper { pdf: None, cite, page_url } => {
            assert_eq!(cite.title, "A Nature Paper");
            assert_eq!(cite.author.len(), 1);
            assert_eq!(cite.issued, "2020");
            assert_eq!(cite.container, "Nature");
            assert_eq!(cite.doi, "10.1038/s41586-020-0001-1");
            assert_eq!(cite.src, "doi");
            assert_eq!(page_url, "http://doi.org/10.1038/s41586-020-0001-1");
        }
        other => panic!("not a paper: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.iter().filter(|s| s.address == "doi.org/10.1038/s41586-020-0001-1").count(),
        2,
        "the page, then the CSL response: {seen:?}"
    );
}

#[test]
fn a_blocked_publisher_page_uses_doi_metadata() {
    let csl = r#"{
        "type": "journal-article",
        "title": "Deep Learning",
        "author": [{"family": "LeCun", "given": "Yann"}],
        "issued": {"date-parts": [[2015, 5, 28]]},
        "container-title": "Nature",
        "DOI": "10.1145/3292500.3330701"
    }"#;
    let (a, _seen) = web_rec(move |address, headers| {
        let accept = headers.iter().find(|(k, _)| k == "accept").map(|(_, v)| v.as_str()).unwrap_or("");
        match address {
            "doi.org/10.1145/3292500.3330701" if accept == CSL_ACCEPT => {
                (200, "application/vnd.citationstyles.csl+json", String::new(), csl.as_bytes().to_vec())
            }
            "dl.acm.org/doi/10.1145/3292500.3330701" => (403, "text/html", String::new(), b"forbidden".to_vec()),
            _ => (404, "text/html", String::new(), vec![]),
        }
    });
    let page = paper_fetch(&a, "http://dl.acm.org/doi/10.1145/3292500.3330701").expect("fetched");
    match page {
        Page::Paper { pdf: None, cite, page_url } => {
            assert_eq!(cite.title, "Deep Learning");
            assert_eq!(cite.doi, "10.1145/3292500.3330701");
            assert_eq!(cite.src, "doi");
            assert_eq!(page_url, "http://dl.acm.org/doi/10.1145/3292500.3330701");
        }
        other => panic!("not a paper: {other:?}"),
    }
}

#[test]
fn broken_pdf_candidates_fail_one_by_one() {
    let doc = b"%PDF-1.4 real".to_vec();
    let doc2 = doc.clone();
    let (a, seen) = web_rec(move |address, _| match address {
        "example.org/paper" => html(concat!(
            r#"<meta name="citation_title" content="A Paper">"#,
            r#"<meta name="citation_pdf_url" content="/loop">"#,
            r#"<link rel="alternate" type="application/pdf" href="/403.pdf">"#,
            r#"<link rel="alternate" type="application/pdf" href="/fake.pdf">"#,
            r#"<link rel="alternate" type="application/pdf" href="/empty202">"#,
            r#"<link rel="alternate" type="application/pdf" href="http://other.example/429.pdf">"#,
            r#"<link rel="alternate" type="application/pdf" href="http://third.example/real.pdf">"#
        )),
        "example.org/loop" => (302, "text/html", "Location: /loop2\r\n".into(), vec![]),
        "example.org/loop2" => (302, "text/html", "Location: /loop\r\n".into(), vec![]),
        "example.org/403.pdf" => (403, "text/html", String::new(), b"forbidden".to_vec()),
        "example.org/fake.pdf" => (200, "application/pdf", String::new(), b"<!doctype html><title>checking</title>".to_vec()),
        "example.org/empty202" => (202, "application/pdf", String::new(), vec![]),
        "other.example/429.pdf" => (429, "text/html", String::new(), b"slow down".to_vec()),
        "third.example/real.pdf" => (
            200,
            "application/pdf",
            "Content-Disposition: filename=\"real.pdf\"\r\n".into(),
            doc2.clone(),
        ),
        _ => (404, "text/html", String::new(), vec![]),
    });
    let page = paper_fetch(&a, "http://example.org/paper").expect("fetched");
    match page {
        Page::Paper { pdf: Some((bytes, name)), cite, .. } => {
            assert_eq!(bytes, doc);
            assert_eq!(name, "real.pdf");
            assert_eq!(cite.title, "A Paper");
            assert_eq!(cite.src, "page");
            assert_eq!(cite.pdf, "http://third.example/real.pdf");
        }
        other => panic!("not a paper with a PDF: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    for path in [
        "example.org/403.pdf",
        "example.org/fake.pdf",
        "example.org/empty202",
        "other.example/429.pdf",
        "third.example/real.pdf",
    ] {
        assert!(seen.iter().any(|s| s.address == path), "{path} was not tried: {seen:?}");
    }
    assert!(seen.iter().any(|s| s.address == "example.org/loop"), "the redirect loop candidate was tried: {seen:?}");
}

#[test]
fn a_gate_stops_the_pdf_search_before_any_candidate() {
    let (a, seen) = web_rec(|address, _| match address {
        "example.org/paper" => html(concat!(
            r#"<meta name="citation_title" content="A Paper">"#,
            r#"<meta name="citation_doi" content="10.1234/abc">"#,
            r#"<meta name="citation_pdf_url" content="/paper.pdf">"#
        )),
        "example.org/paper.pdf" => (200, "application/pdf", String::new(), b"%PDF-1.4 x".to_vec()),
        _ => (404, "text/html", String::new(), vec![]),
    });
    let gate = |cite: &gleanash_core::cite::Cite| cite.doi == "10.1234/abc";
    let page = paper_fetch_gated(&a, "http://example.org/paper", &gate).expect("fetched");
    match page {
        Page::Paper { pdf: None, cite, .. } => assert_eq!(cite.doi, "10.1234/abc"),
        other => panic!("expected a paper without a PDF: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    assert!(!seen.iter().any(|s| s.address == "example.org/paper.pdf"), "the PDF candidate was not fetched: {seen:?}");
}

#[test]
fn arxiv_version_comes_from_the_pdf_redirect_end_or_the_abs_page() {
    // The abs page names the version; the PDF is named without one.
    let doc = b"%PDF-1.5 versioned".to_vec();
    let doc2 = doc.clone();
    let (a, _) = web_rec(move |address, _| match address {
        "arxiv.org/abs/1706.03762" => html(concat!(
            r#"<meta name="citation_title" content="Attention Is All You Need">"#,
            r#"<meta name="citation_arxiv_id" content="1706.03762v7">"#,
            r#"<meta name="citation_pdf_url" content="http://arxiv.org/pdf/1706.03762">"#
        )),
        "arxiv.org/pdf/1706.03762" => (200, "application/pdf", String::new(), doc2.clone()),
        _ => (404, "text/html", String::new(), vec![]),
    });
    match paper_fetch(&a, "http://arxiv.org/abs/1706.03762").expect("fetched") {
        Page::Paper { cite, .. } => assert_eq!(cite.arxiv, "1706.03762v7"),
        other => panic!("not a paper: {other:?}"),
    }

    // The abs page has no version; the PDF redirect ends at the versioned address.
    let doc3 = doc.clone();
    let (a, _) = web_rec(move |address, _| match address {
        "arxiv.org/abs/1706.03762" => html(concat!(
            r#"<meta name="citation_title" content="Attention Is All You Need">"#,
            r#"<meta name="citation_arxiv_id" content="1706.03762">"#,
            r#"<meta name="citation_pdf_url" content="http://arxiv.org/pdf/1706.03762">"#
        )),
        "arxiv.org/pdf/1706.03762" => moved("http://arxiv.org/pdf/1706.03762v7"),
        "arxiv.org/pdf/1706.03762v7" => (200, "application/pdf", String::new(), doc3.clone()),
        _ => (404, "text/html", String::new(), vec![]),
    });
    match paper_fetch(&a, "http://arxiv.org/abs/1706.03762").expect("fetched") {
        Page::Paper { cite, .. } => assert_eq!(cite.arxiv, "1706.03762v7"),
        other => panic!("not a paper: {other:?}"),
    }
}

#[test]
fn pdf_candidates_are_capped_and_deduplicated() {
    let mut head = String::from(r#"<meta name="citation_title" content="Many">"#);
    head.push_str(r#"<meta name="citation_pdf_url" content="http://a.example/dup.pdf?x=1">"#);
    head.push_str(r#"<link rel="alternate" type="application/pdf" href="http://a.example/dup.pdf?x=2">"#);
    // Candidates on separate hosts: six are tried, the seventh is not.
    for host in ["b", "b", "c", "d", "e", "f", "g"] {
        head.push_str(&format!(r#"<link rel="alternate" type="application/pdf" href="http://{host}.example/p.pdf">"#));
    }
    let (a, seen) = web_rec(move |address, _| {
        if address == "example.org/many" {
            html(&head)
        } else {
            (403, "text/html", String::new(), vec![])
        }
    });
    let page = paper_fetch(&a, "http://example.org/many").expect("fetched");
    match page {
        Page::Paper { pdf: None, cite, .. } => assert_eq!(cite.title, "Many"),
        other => panic!("not a paper: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    let tried: Vec<&str> = seen
        .iter()
        .map(|s| s.address.as_str())
        .filter(|a| !a.starts_with("CONNECT ") && *a != "example.org/many")
        .collect();
    assert_eq!(tried.len(), 6, "at most six candidates: {tried:?}");
    assert_eq!(tried.iter().filter(|a| a.starts_with("a.example/dup.pdf")).count(), 1, "queries are dropped: {tried:?}");
    assert!(!tried.iter().any(|a| a.starts_with("g.example/")), "the seventh candidate is not tried: {tried:?}");
}

#[test]
fn five_failures_skip_the_host_for_the_rest_of_the_round() {
    let (a, seen) = web_rec(|_, _| (403, "text/html", String::new(), vec![]));
    let mut limiter = crate::paper::Limiter::none();
    for i in 0..6 {
        let r = paper_fetch_lim(&a, &format!("http://bad.example/page{i}"), &mut limiter);
        assert!(r.is_err(), "attempt {i}");
    }
    assert_eq!(seen.lock().unwrap().len(), 5, "the sixth request is skipped after five failures");
}

#[test]
fn a_blog_page_keeps_the_old_picture_rule() {
    let (a, seen) = web_rec(|address, _| match address {
        "example.com/blog" => html(r#"<title>A blog</title><meta property="og:image" content="/logo.png">"#),
        "example.com/title-only" => {
            html(r#"<meta name="citation_title" content="Only a title"><meta property="og:image" content="/logo.png">"#)
        }
        "example.com/logo.png" => (200, "image/png", String::new(), b"\x89PNG\r\n\x1a\n".to_vec()),
        _ => (404, "text/html", String::new(), vec![]),
    });
    for (path, title) in [("/blog", "A blog"), ("/title-only", "")] {
        let page = paper_fetch(&a, &format!("http://example.com{path}")).unwrap();
        match page {
            Page::Image(bytes, name, got_title) => {
                assert_eq!(name, "logo.png");
                assert!(bytes.starts_with(b"\x89PNG"));
                assert_eq!(got_title, title);
            }
            other => panic!("{path}: not an image page: {other:?}"),
        }
    }
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|s| !s.address.contains("doi.org")), "no DOI lookup for a blog: {seen:?}");
}

fn non_connect(seen: &[Seen]) -> Vec<String> {
    seen.iter().filter(|s| !s.address.starts_with("CONNECT ")).map(|s| s.address.clone()).collect()
}

const CSL_DEEP_LEARNING: &str = r#"{
    "type": "journal-article",
    "title": "Deep Learning",
    "author": [{"family": "LeCun", "given": "Yann"}],
    "issued": {"date-parts": [[2015, 5, 28]]},
    "container-title": "Nature",
    "DOI": "10.1145/3292500.3330701"
}"#;

#[test]
fn openalex_open_copy_candidates_follow_the_responses_order() {
    let csl = CSL_DEEP_LEARNING;
    let oa = r#"{
        "best_oa_location": {"pdf_url": "http://best.example/paper.pdf"},
        "locations": [
            {"pdf_url": "http://bad.example/paper.pdf"},
            {"pdf_url": null},
            {"landing_page_url": "http://nolink.example/"},
            {"pdf_url": "http://good.example/paper.pdf"},
            {"pdf_url": "http://later.example/paper.pdf"}
        ]
    }"#;
    let doc = b"%PDF-1.4 open copy".to_vec();
    let doc2 = doc.clone();
    let (a, seen) = web_rec(move |address, headers| {
        let accept = headers.iter().find(|(k, _)| k == "accept").map(|(_, v)| v.as_str()).unwrap_or("");
        match address {
            "dl.acm.org/doi/10.1145/3292500.3330701" => (403, "text/html", String::new(), b"forbidden".to_vec()),
            "doi.org/10.1145/3292500.3330701" if accept == CSL_ACCEPT => {
                (200, "application/vnd.citationstyles.csl+json", String::new(), csl.as_bytes().to_vec())
            }
            "api.openalex.org/works/doi:10.1145/3292500.3330701?select=best_oa_location,locations" => {
                (200, "application/json", String::new(), oa.as_bytes().to_vec())
            }
            "best.example/paper.pdf" => (403, "text/html", String::new(), b"no".to_vec()),
            "bad.example/paper.pdf" => (429, "text/html", String::new(), b"slow".to_vec()),
            "good.example/paper.pdf" => (200, "application/pdf", String::new(), doc2.clone()),
            _ => (404, "text/html", String::new(), vec![]),
        }
    });
    let page = paper_fetch(&a, "http://dl.acm.org/doi/10.1145/3292500.3330701").expect("fetched");
    match page {
        Page::Paper { pdf: Some((bytes, name)), cite, .. } => {
            assert_eq!(bytes, doc);
            assert_eq!(name, "paper.pdf");
            assert_eq!(cite.title, "Deep Learning");
            assert_eq!(cite.doi, "10.1145/3292500.3330701");
            assert_eq!(cite.pdf, "http://good.example/paper.pdf");
        }
        other => panic!("not a paper with a PDF: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    let bare = non_connect(&seen);
    let pdfs: Vec<&str> = bare.iter().map(String::as_str).filter(|a| a.ends_with("/paper.pdf")).collect();
    assert_eq!(pdfs, ["best.example/paper.pdf", "bad.example/paper.pdf", "good.example/paper.pdf"], "{seen:?}");
    let asked: Vec<&str> = bare.iter().map(String::as_str).filter(|a| a.contains("api.openalex.org")).collect();
    assert_eq!(asked, ["api.openalex.org/works/doi:10.1145/3292500.3330701?select=best_oa_location,locations"]);
    for s in seen.iter().filter(|s| s.address.contains("api.openalex.org")) {
        assert!(!s.address.contains("mailto") && !s.address.contains('@'), "{:?}", s.address);
        for (k, v) in &s.headers {
            let low = v.to_ascii_lowercase();
            assert!(!low.contains("mailto") && !low.contains('@'), "OpenAlex must not carry an e-mail: {k}: {v}");
        }
    }
}

#[test]
fn openalex_candidates_share_the_six_candidate_limit() {
    let oa = r#"{
        "best_oa_location": {"pdf_url": "http://o1.example/p.pdf"},
        "locations": [
            {"pdf_url": "http://o2.example/p.pdf"},
            {"pdf_url": "http://o3.example/p.pdf"},
            {"pdf_url": "http://o4.example/p.pdf"}
        ]
    }"#;
    let (a, seen) = web_rec(move |address, _| {
        let head = concat!(
            r#"<meta name="citation_title" content="Many candidates">"#,
            r#"<meta name="citation_doi" content="10.5555/many">"#,
            r#"<link rel="alternate" type="application/pdf" href="http://p1.example/p.pdf">"#,
            r#"<link rel="alternate" type="application/pdf" href="http://p2.example/p.pdf">"#,
            r#"<link rel="alternate" type="application/pdf" href="http://p3.example/p.pdf">"#,
            r#"<link rel="alternate" type="application/pdf" href="http://p4.example/p.pdf">"#
        );
        match address {
            "example.org/paper" => html(head),
            "api.openalex.org/works/doi:10.5555/many?select=best_oa_location,locations" => {
                (200, "application/json", String::new(), oa.as_bytes().to_vec())
            }
            _ => (403, "text/html", String::new(), b"no".to_vec()),
        }
    });
    let page = paper_fetch(&a, "http://example.org/paper").expect("fetched");
    match page {
        Page::Paper { pdf: None, cite, .. } => assert_eq!(cite.title, "Many candidates"),
        other => panic!("not a paper: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    let bare = non_connect(&seen);
    let tried: Vec<&str> = bare.iter().map(String::as_str).filter(|a| a.contains(".example/p.pdf")).collect();
    assert_eq!(
        tried,
        [
            "p1.example/p.pdf",
            "p2.example/p.pdf",
            "p3.example/p.pdf",
            "p4.example/p.pdf",
            "o1.example/p.pdf",
            "o2.example/p.pdf"
        ],
        "six PDF candidates in all: {seen:?}"
    );
    assert!(!bare.iter().any(|a| a.starts_with("o3.example") || a.starts_with("o4.example")), "{seen:?}");
}

#[test]
fn openalex_skips_addresses_already_tried() {
    let oa = r#"{
        "best_oa_location": {"pdf_url": "http://dup.example/pdf/a.pdf?mirror=1"},
        "locations": [
            {"pdf_url": "http://dup.example/pdf/a.pdf"},
            {"pdf_url": "http://good.example/ok.pdf"}
        ]
    }"#;
    let doc = b"%PDF-1.6 again".to_vec();
    let doc2 = doc.clone();
    let (a, seen) = web_rec(move |address, _| match address {
        "example.org/paper" => html(concat!(
            r#"<meta name="citation_title" content="Dup">"#,
            r#"<meta name="citation_doi" content="10.5555/dup">"#,
            r#"<meta name="citation_pdf_url" content="http://dup.example/pdf/a.pdf">"#
        )),
        "api.openalex.org/works/doi:10.5555/dup?select=best_oa_location,locations" => {
            (200, "application/json", String::new(), oa.as_bytes().to_vec())
        }
        "dup.example/pdf/a.pdf" => (403, "text/html", String::new(), b"no".to_vec()),
        "good.example/ok.pdf" => (200, "application/pdf", String::new(), doc2.clone()),
        _ => (404, "text/html", String::new(), vec![]),
    });
    let page = paper_fetch(&a, "http://example.org/paper").expect("fetched");
    match page {
        Page::Paper { pdf: Some((bytes, _)), cite, .. } => {
            assert_eq!(bytes, doc);
            assert_eq!(cite.pdf, "http://good.example/ok.pdf");
        }
        other => panic!("not a paper with a PDF: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    let bare = non_connect(&seen);
    assert_eq!(bare.iter().filter(|a| a.contains("dup.example")).count(), 1, "{seen:?}");
    assert!(!bare.iter().any(|a| a.contains("mirror")), "a tried address is not requested again: {seen:?}");
    assert!(bare.iter().any(|a| a == "good.example/ok.pdf"), "{seen:?}");
}

#[test]
fn openalex_failures_are_skipped_quietly() {
    let csl = r#"{"type":"journal-article","title":"Blocked","DOI":"10.1038/nature14539"}"#;
    let mut big = b"{\"best_oa_location\":{\"pdf_url\":\"http://big.example/p.pdf\"},\"pad\":\"".to_vec();
    big.resize(1024 * 1024 + 64, b'a');
    let cases: Vec<(u16, &'static str, Vec<u8>)> = vec![
        (401, "application/json", br#"{"error":"key required"}"#.to_vec()),
        (429, "application/json", br#"{"error":"rate limit"}"#.to_vec()),
        (200, "text/html", b"<html>not json</html>".to_vec()),
        (200, "application/json", br#"{"results":[]}"#.to_vec()),
        (200, "application/json", big),
    ];
    for (status, content_type, body) in cases {
        let csl = csl.to_string();
        let (a, seen) = web_rec(move |address, headers| {
            let accept = headers.iter().find(|(k, _)| k == "accept").map(|(_, v)| v.as_str()).unwrap_or("");
            match address {
                "doi.org/10.1038/nature14539" if accept == CSL_ACCEPT => {
                    (200, "application/vnd.citationstyles.csl+json", String::new(), csl.as_bytes().to_vec())
                }
                "doi.org/10.1038/nature14539" => html("<title>Just a moment...</title>"),
                "api.openalex.org/works/doi:10.1038/nature14539?select=best_oa_location,locations" => {
                    (status, content_type, String::new(), body.clone())
                }
                _ => (404, "text/html", String::new(), vec![]),
            }
        });
        let page = paper_fetch(&a, "http://doi.org/10.1038/nature14539").expect("fetched");
        match page {
            Page::Paper { pdf: None, cite, .. } => {
                assert_eq!(cite.title, "Blocked", "{status} {content_type}");
                assert_eq!(cite.doi, "10.1038/nature14539");
            }
            other => panic!("not a paper without a PDF ({status}): {other:?}"),
        }
        let seen = seen.lock().unwrap();
        assert!(!seen.iter().any(|s| s.address.contains("big.example")), "{status}: {seen:?}");
    }
}

#[test]
fn open_copy_off_sends_no_openalex_request() {
    let csl = r#"{"type":"journal-article","title":"Blocked","DOI":"10.1038/nature14539"}"#;
    let (a, seen) = web_rec(move |address, headers| {
        let accept = headers.iter().find(|(k, _)| k == "accept").map(|(_, v)| v.as_str()).unwrap_or("");
        match address {
            "doi.org/10.1038/nature14539" if accept == CSL_ACCEPT => {
                (200, "application/vnd.citationstyles.csl+json", String::new(), csl.as_bytes().to_vec())
            }
            "doi.org/10.1038/nature14539" => html("<title>Just a moment...</title>"),
            "api.openalex.org/works/doi:10.1038/nature14539?select=best_oa_location,locations" => (
                200,
                "application/json",
                String::new(),
                br#"{"best_oa_location":{"pdf_url":"http://good.example/p.pdf"}}"#.to_vec(),
            ),
            "good.example/p.pdf" => (200, "application/pdf", String::new(), b"%PDF-1.4 no".to_vec()),
            _ => (404, "text/html", String::new(), vec![]),
        }
    });
    let mut limiter = crate::paper::Limiter::none();
    let endpoints = crate::paper::Endpoints { open_copy: false, ..paper_endpoints() };
    let page = fetch_with_in(&a, "http://doi.org/10.1038/nature14539", &mut limiter, &endpoints, None).expect("fetched");
    match page {
        Page::Paper { pdf: None, cite, .. } => {
            assert_eq!(cite.title, "Blocked");
            assert_eq!(cite.doi, "10.1038/nature14539");
        }
        other => panic!("not a paper: {other:?}"),
    }
    let seen = seen.lock().unwrap();
    assert!(
        !seen.iter().any(|s| s.address.contains("openalex") || s.address.contains("good.example")),
        "the setting is off: no OpenAlex request: {seen:?}"
    );
}

/// The real sites: `cargo test -p gleanash --lib fetch::tests::real_sites -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_pdf() {
    let page = fetch_page("https://arxiv.org/pdf/1706.03762").expect("fetched");
    match page {
        Page::Paper { pdf: Some((bytes, name)), cite, .. } => {
            assert!(bytes.starts_with(b"%PDF-"), "not a PDF: {name}");
            assert!(name.ends_with(".pdf"), "{name}");
            assert!(bytes.len() > 100_000, "{name}: {} bytes", bytes.len());
            assert_eq!(cite.title, "Attention Is All You Need");
            assert_eq!(cite.arxiv, "1706.03762v7", "the version of the fetched PDF");
            println!("{name}\n  PDF {} bytes\n  {}", bytes.len(), cite.title);
        }
        other => panic!("not a paper PDF: {}", other.title()),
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
        ("https://x.com/SpaceX/status/1960812698037518540", true), // only photos: a link too, while X gives no tags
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

/// The real open sites: `cargo test -p gleanash --lib fetch::tests::real_papers -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_papers() {
    let mut failed = vec![];
    for url in [
        "https://arxiv.org/abs/1706.03762",
        "https://arxiv.org/pdf/1706.03762",
        "https://aclanthology.org/N19-1423/",
        "https://proceedings.mlr.press/v139/radford21a.html",
        "https://openaccess.thecvf.com/content_cvpr_2016/html/He_Deep_Residual_Learning_CVPR_2016_paper.html",
        "https://proceedings.neurips.cc/paper/2017/hash/3f5ee243547dee91fbd053c1c4a845aa-Abstract.html",
        "https://doi.org/10.18653/v1/N19-1423",
    ] {
        match fetch_page(url) {
            Ok(Page::Paper { pdf, cite, page_url }) => {
                let pdf_ok = pdf
                    .as_ref()
                    .is_some_and(|(bytes, name)| bytes.starts_with(b"%PDF-") && name.ends_with(".pdf"));
                println!(
                    "{url}\n  title {:?}\n  authors {} doi {:?} arxiv {:?} pdf {:?} page {page_url}",
                    cite.title,
                    cite.author.len(),
                    cite.doi,
                    cite.arxiv,
                    pdf.as_ref().map(|(bytes, name)| (bytes.len(), name.as_str()))
                );
                if !pdf_ok || cite.title.is_empty() {
                    failed.push(url);
                }
            }
            Err(e) => {
                println!("{url}\n  error: {e}");
                failed.push(url);
            }
            Ok(other) => {
                println!("{url}\n  not a paper with a PDF: {:?}", other.title());
                failed.push(url);
            }
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

/// A publisher-blocked DOI with an open copy on arXiv:
/// `cargo test -p gleanash --lib fetch::tests::real_open_copy -- --ignored --nocapture`.
#[test]
#[ignore]
fn real_open_copy() {
    let page = fetch_page("https://doi.org/10.1109/tpami.2016.2577031").expect("fetched");
    match page {
        Page::Paper { pdf: Some((bytes, name)), cite, .. } => {
            assert!(bytes.starts_with(b"%PDF-"), "not a PDF: {name}");
            assert!(name.ends_with(".pdf"), "{name}");
            assert!(bytes.len() > 100_000, "{name}: {} bytes", bytes.len());
            assert!(cite.title.contains("Faster R-CNN"), "{:?}", cite.title);
            assert_eq!(cite.doi, "10.1109/tpami.2016.2577031");
            assert!(cite.pdf.contains("arxiv.org/pdf/1506.01497"), "{}", cite.pdf);
            println!("{name}\n  PDF {} bytes\n  {}\n  {}", bytes.len(), cite.title, cite.pdf);
        }
        other => panic!("not a paper with an open copy: {:?}", other.title()),
    }
}
