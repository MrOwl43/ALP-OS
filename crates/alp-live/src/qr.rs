// SPDX-License-Identifier: AGPL-3.0-or-later
//! QR codes as SVG (qrcodegen) for the phone address and the chain words.

use std::fmt::Write as _;

use qrcodegen::{QrCode, QrCodeEcc};

/// An SVG drawing of `text` as a QR code with a 4-module quiet zone, black
/// on white, scalable (the UI sets the size).
pub fn svg(text: &str) -> Option<String> {
    let qr = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let border = 4;
    let size = qr.size() + border * 2;
    let mut path = String::new();
    for y in 0..qr.size() {
        for x in 0..qr.size() {
            if qr.get_module(x, y) {
                let _ = write!(path, "M{},{}h1v1h-1z", x + border, y + border);
            }
        }
    }
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {size} {size}\" shape-rendering=\"crispEdges\"><rect width=\"100%\" height=\"100%\" fill=\"#fff\"/><path d=\"{path}\" fill=\"#000\"/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn makes_an_svg() {
        let s = super::svg("https://192.168.1.23").unwrap();
        assert!(s.starts_with("<svg") && s.ends_with("</svg>"));
        // Version 2 (25 modules) plus the quiet zone.
        assert!(s.contains("viewBox=\"0 0 33 33\""), "{s}");
    }

    #[test]
    fn svg_edges() {
        // Helper to extract the numeric value N from the viewBox attribute.
        let viewbox_n = |svg: &str| -> usize {
            let start = svg
                .find("viewBox=\"0 0 ")
                .expect("SVG should contain a viewBox");
            let rest = &svg[start + "viewBox=\"0 0 ".len()..];
            let mut parts = rest.split_whitespace();
            let n_str = parts.next().expect("viewBox should have first dimension");
            n_str
                .parse()
                .expect("viewBox first dimension should be a number")
        };

        // 1. Empty string: SVG should be Some with viewBox 29x29.
        let empty_opt = super::svg("");
        assert!(empty_opt.is_some(), "svg(\"\") should return Some");
        let empty_svg = empty_opt.unwrap();
        assert!(
            empty_svg.starts_with("<svg"),
            "svg(\"\") should start with '<svg'"
        );
        assert!(
            empty_svg.ends_with("</svg>"),
            "svg(\"\") should end with '</svg>'"
        );
        assert!(
            empty_svg.contains("viewBox=\"0 0 29 29\""),
            "svg(\"\") should have viewBox 29x29"
        );
        let n_empty = viewbox_n(&empty_svg);
        assert!(n_empty == 29, "viewBox size {} should equal 29", n_empty);

        // 2. 1 KB text: SVG should be Some and contain a viewBox.
        let one_k = "a".repeat(1024);
        let one_k_svg_opt = super::svg(&one_k);
        assert!(one_k_svg_opt.is_some(), "svg(1KB) should return Some");
        let one_k_svg = one_k_svg_opt.unwrap();
        assert!(
            one_k_svg.starts_with("<svg"),
            "svg(1KB) should start with '<svg'"
        );
        assert!(
            one_k_svg.ends_with("</svg>"),
            "svg(1KB) should end with '</svg>'"
        );
        assert!(
            one_k_svg.contains("viewBox=\"0 0 "),
            "svg(1KB) should contain a viewBox"
        );
        let n_one_k = viewbox_n(&one_k_svg);
        assert!(n_one_k >= 29, "viewBox size {} should be >= 29", n_one_k);
        assert!(n_one_k % 2 == 1, "viewBox size {} should be odd", n_one_k);

        // 3. 5 KB text: SVG should be None.
        let five_k = "a".repeat(5 * 1024);
        assert!(super::svg(&five_k).is_none(), "svg(5KB) should return None");

        // 4. 2331 bytes: SVG should be Some; 2332 bytes: None.
        let max_ok = "a".repeat(2331);
        let max_ok_svg_opt = super::svg(&max_ok);
        assert!(max_ok_svg_opt.is_some(), "svg(2331) should return Some");
        let max_ok_svg = max_ok_svg_opt.unwrap();
        let n_max_ok = viewbox_n(&max_ok_svg);
        assert!(n_max_ok >= 29, "viewBox size {} should be >= 29", n_max_ok);
        assert!(n_max_ok % 2 == 1, "viewBox size {} should be odd", n_max_ok);

        let too_many = "a".repeat(2332);
        assert!(
            super::svg(&too_many).is_none(),
            "svg(2332) should return None"
        );

        // 5. SVG should never contain <script> tags.
        assert!(
            !one_k_svg.contains("<script"),
            "svg(1KB) should not contain '<script'"
        );
        assert!(
            !max_ok_svg.contains("<script"),
            "svg(2331) should not contain '<script'"
        );

        // 6. Text with HTML tags/entities should not appear verbatim.
        let html_text = "<b>&\"x\"</b>";
        let html_svg_opt = super::svg(html_text).expect("svg(html_text) should return Some");
        let html_svg = html_svg_opt;
        assert!(
            !html_svg.contains("<b>"),
            "svg(html_text) should not contain '<b>'"
        );
        assert!(
            !html_svg.contains("&\""),
            "svg(html_text) should not contain '&\"'"
        );
        assert!(
            !html_svg.contains("<script"),
            "svg(html_text) should not contain '<script'"
        );

        // 7. Verify viewBox numbers for selected cases are odd and >= 29.
        let cases = [empty_svg.as_str(), one_k_svg.as_str(), max_ok_svg.as_str()];
        for svg in &cases {
            let n = viewbox_n(svg);
            assert!(n % 2 == 1, "viewBox size {} is odd", n);
            assert!(n >= 29, "viewBox size {} >= 29", n);
        }
    }
}
