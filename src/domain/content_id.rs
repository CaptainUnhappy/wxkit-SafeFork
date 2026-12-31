use super::article_xml;

pub(super) enum ArticleId {
    Long(String, u64, u64),
    Short(String),
}

impl ArticleId {
    fn parse(value: &str, legacy: bool) -> Option<Self> {
        let url = article_xml::article_url(value)?;
        if let Some(slug) = url.path().strip_prefix("/s/") {
            return Some(Self::Short(slug.to_owned()));
        }
        let mut biz = None;
        let mut mid = None;
        let mut idx = None;
        // 旧回执按表单规则解析，保留其对加号和重复参数的处理。
        let query = url.query()?;
        let escaped;
        let query = if !legacy && query.contains('+') {
            escaped = query.replace('+', "%2B");
            &escaped
        } else {
            query
        };
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            match key.as_ref() {
                "__biz" if !legacy && biz.is_some() => return None,
                "mid" if !legacy && mid.is_some() => return None,
                "idx" if !legacy && idx.is_some() => return None,
                "__biz" => biz = Some(value.into_owned()),
                "mid" => mid = Some(value),
                "idx" => idx = Some(value),
                _ => {}
            }
        }
        let biz = biz?;
        if biz.is_empty() || (!legacy && !valid_part(&biz)) {
            return None;
        }
        Some(Self::Long(biz, mid?.parse().ok()?, idx?.parse().ok()?))
    }

    pub fn id(&self) -> String {
        match self {
            Self::Long(biz, mid, idx) => format!("mp:{biz}:{mid}:{idx}"),
            Self::Short(slug) => format!("mp:s:{slug}"),
        }
    }

    // 已持久化的 articles new 回执使用旧格式，避免升级后重复推送。
    pub fn receipt_id(value: &str) -> String {
        match Self::parse(value, true) {
            Some(Self::Long(biz, mid, idx)) => format!("mp.weixin.qq.com/s:{mid}:{idx}:{biz}"),
            Some(Self::Short(slug)) => format!("mp.weixin.qq.com/s/{slug}"),
            None => value.to_owned(),
        }
    }
}

pub(super) fn article(value: &str) -> Option<String> {
    Some(ArticleId::parse(value, false)?.id())
}

fn valid_part(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_=+/".contains(&b))
}

pub(super) fn feed_id(field: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["objectId", "id"]
        .into_iter()
        .filter_map(field)
        .find(|s| valid_part(s) && s != "0")
}

pub(super) fn finder(id: &str) -> Option<String> {
    (valid_part(id) && id != "0").then(|| format!("finder:{id}"))
}

pub(super) fn live(id: &str) -> Option<String> {
    (valid_part(id) && id != "0").then(|| format!("live:{id}"))
}

pub(super) fn parse(id: &str) -> Option<String> {
    let mut parts = id.split(':');
    let (kind, key) = (parts.next()?, parts.next()?);
    match (kind, parts.next(), parts.next(), parts.next()) {
        ("finder", None, None, None) => finder(key),
        ("live", None, None, None) => live(key),
        ("mp", Some(slug), None, None) if key == "s" => {
            article(&format!("https://mp.weixin.qq.com/s/{slug}")).filter(|value| value == id)
        }
        ("mp", Some(mid), Some(idx), None) if valid_part(key) => {
            Some(ArticleId::Long(key.to_owned(), mid.parse().ok()?, idx.parse().ok()?).id())
        }
        _ => None,
    }
}

// 传播结果只携带定位文章所需的参数，移除分享链路和访问凭据。
pub(super) fn public_url(value: &str) -> Option<String> {
    let mut url = article_xml::article_url(value)?;
    let id = ArticleId::parse(value, false)?;
    let sn = url
        .query_pairs()
        .find(|(k, v)| k == "sn" && valid_part(v))
        .map(|(_, v)| v.into_owned());
    url.set_fragment(None);
    url.set_query(None);
    if let ArticleId::Long(biz, mid, idx) = id {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("__biz", &biz)
            .append_pair("mid", &mid.to_string())
            .append_pair("idx", &idx.to_string());
        if let Some(sn) = sn {
            query.append_pair("sn", &sn);
        }
    }
    Some(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_ids_and_legacy_receipts() {
        let a = "http://mp.weixin.qq.com/s?mid=002&idx=1&__biz=A%3D&scene=4#rd";
        let b = "https://mp.weixin.qq.com/s?__biz=A=&mid=2&idx=1&sn=x";
        assert_eq!(article(a), article(b));
        assert_eq!(article(a).unwrap(), "mp:A=:2:1");
        assert_eq!(ArticleId::receipt_id(a), "mp.weixin.qq.com/s:2:1:A=");
        assert_eq!(
            article("https://mp.weixin.qq.com/s/a-B_?scene=2").unwrap(),
            "mp:s:a-B_"
        );
        for url in [
            "https://mp.weixin.qq.com/s?mid=2",
            "https://mp.weixin.qq.com.example/s/x",
            "https://mp.weixin.qq.com/cgi-bin/login",
            "https://user@mp.weixin.qq.com/s/x",
        ] {
            assert!(article(url).is_none());
        }
        assert_eq!(
            finder("18446744073709551615").unwrap(),
            "finder:18446744073709551615"
        );
        assert_eq!(live("42").unwrap(), "live:42");
        assert!(live("0").is_none() && finder("https://a").is_none());
    }

    #[test]
    fn long_urls_keep_base64_and_legacy_receipt_semantics() {
        let raw = "https://mp.weixin.qq.com/s?__biz=a+b&mid=1&idx=2";
        assert_eq!(ArticleId::receipt_id(raw), "mp.weixin.qq.com/s:1:2:a b");
        assert_eq!(article(raw), article(&raw.replace('+', "%2B")));
        assert_eq!(article(raw).as_deref(), Some("mp:a+b:1:2"));
        assert_eq!(article(&public_url(raw).unwrap()), article(raw));
        let duplicate = format!("{raw}&mid=3");
        assert!(article(&duplicate).is_none());
        assert!(public_url(&duplicate).is_none());
        assert_eq!(
            ArticleId::receipt_id(&duplicate),
            "mp.weixin.qq.com/s:3:2:a b"
        );
    }

    #[test]
    fn identifiers_round_trip_and_share_urls_drop_credentials() {
        for id in ["mp:A=:2:1", "mp:s:abc_DE-", "finder:123", "live:123"] {
            assert_eq!(parse(id).as_deref(), Some(id));
        }
        for id in [
            "mp:s:",
            "mp:a:1",
            "mp:s:slug?token=x",
            "live:0",
            "finder:",
            "other:42",
        ] {
            assert!(parse(id).is_none());
        }
        let url = "https://mp.weixin.qq.com/s?__biz=A&mid=1&idx=2&sn=x&token=y#z";
        assert_eq!(
            public_url(url).unwrap(),
            "https://mp.weixin.qq.com/s?__biz=A&mid=1&idx=2&sn=x"
        );
        assert_eq!(
            public_url("http://mp.weixin.qq.com/s/test?scene=x").unwrap(),
            "https://mp.weixin.qq.com/s/test"
        );
    }
}
