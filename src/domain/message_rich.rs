use super::{element, tag_text};
use crate::domain::{
    article_xml::{card_field, elements},
    content_id,
    sns::redact,
};
use serde_json::{json, Value};

pub(super) fn forwarded(body: &str) -> Vec<Value> {
    let Some(record) = element(body, "recorditem") else {
        return vec![];
    };
    let xml = if record.starts_with('<') && !record.starts_with("<![CDATA[") {
        record.to_owned()
    } else {
        tag_text(body, "recorditem").unwrap_or_default()
    };
    let Some(nodes) = elements(&xml) else {
        return vec![];
    };
    let Some(list) = nodes.iter().find(|n| n.name == "datalist") else {
        return vec![];
    };
    let mut items = Vec::new();
    for n in list
        .children
        .iter()
        .map(|&i| &nodes[i])
        .filter(|n| n.name == "dataitem")
    {
        let field = |names: &[&str]| {
            names.iter().find_map(|name| {
                n.children
                    .iter()
                    .map(|&i| &nodes[i])
                    .find(|c| c.name == *name)?
                    .text(&xml)
                    .filter(|text| !has_finder(text))
            })
        };
        let ty = n
            .attribute("datatype")
            .or_else(|| field(&["datatype"]))
            .and_then(|s| s.parse::<u32>().ok());
        let title = field(&["datatitle", "title"]);
        let filename = field(&["filename", "datafilename"])
            .or_else(|| title.clone().filter(|_| ty == Some(8)));
        items.push(json!({
            "sender":field(&["sourcename","fromusr","sender"]),
            "time":field(&["sourcetime","srcMsgCreateTime","createtime"]),
            "type":ty,"content":field(&["datadesc","content","desc"]),
            "title":title,"filename":filename,
            "size_bytes":field(&["datasize","totallen","size"]).and_then(|s|s.parse::<u64>().ok())
        }));
    }
    items
}

pub(in crate::domain) fn meta(kind: &str, body: &str) -> Option<Value> {
    let mut value = match kind {
        "video_channel_live" => {
            let nodes = elements(body)?;
            let live = card_field(&nodes, "finderLive")?;
            let field = |name| live.child(&nodes, name)?.text(body);
            json!({
                "feed_id": field("finderObjectID"),
                "live_id": field("finderLiveID"),
                "object_nonce_id": field("finderNonceID"),
                "username": field("finderUsername"),
                "author": field("nickname"),
                "desc": field("desc"),
                "live_status": field("liveStatus"),
                "replay_status": field("replayStatus")
            })
        }
        "video_channel" => {
            let nodes = elements(body)?;
            let feed = card_field(&nodes, "finderFeed")?;
            let field = |name: &str| feed.child(&nodes, name)?.text(body);
            let media = feed
                .child(&nodes, "mediaList")
                .and_then(|list| list.child(&nodes, "media"));
            let media_field = |name| media?.child(&nodes, name)?.text(body);
            // 微信标识可能超过 JavaScript 的安全整数范围，保留原字符串。
            // 不提取媒体 URL（url/coverUrl/thumbUrl），避免默认输出泄露带访问凭据的 CDN 地址。
            json!({
                "feed_id": content_id::feed_id(field),
                "object_nonce_id": field("objectNonceId").filter(|s| !s.is_empty()),
                "export_id": field("exportId").filter(|s| !s.is_empty()),
                "author": field("nickname"),
                "username": field("username"),
                "title": field("title").or_else(|| card_field(&nodes, "title")?.text(body)),
                "desc": field("desc"),
                "create_time": field("createtime").and_then(|t| t.parse::<i64>().ok()),
                "feed_type": field("feedType").and_then(|t| t.parse::<u32>().ok()),
                "media_count": field("mediaCount").and_then(|t| t.parse::<u32>().ok()),
                "media_type": media_field("mediaType").and_then(|t| t.parse::<u32>().ok()),
                "duration_secs": media_field("videoPlayDuration").and_then(|t| t.parse::<u64>().ok()),
                "width": media_field("width").and_then(|t| t.parse::<u64>().ok()),
                "height": media_field("height").and_then(|t| t.parse::<u64>().ok())
            })
        }
        "miniprogram" => {
            let app = element(body, "weappinfo")?;
            json!({"title":tag_text(body,"title"),"app_id":tag_text(app,"appid"),
                "username":tag_text(app,"username"),"name":tag_text(body,"sourcedisplayname")})
        }
        "quote" => {
            let r = element(body, "refermsg")?;
            json!({"display_name":tag_text(r,"displayname"),"username":tag_text(r,"chatusr").or_else(||tag_text(r,"fromusr")),"content":tag_text(r,"content").filter(|s| !has_finder(s)),"server_id":tag_text(r,"svrid").and_then(|s|s.parse::<i64>().ok())})
        }
        "link" => {
            let nodes = elements(body)?;
            let field = |name| {
                card_field(&nodes, name)?
                    .text(body)
                    .filter(|s| !has_finder(s))
            };
            json!({"title":field("title"),"desc":field("des").or_else(||field("desc")),
                "url":field("url").map(|u|redact(&u)),
                "source":field("sourcedisplayname").or_else(||field("appname"))
                    .or_else(|| element(body,"appinfo").and_then(|app|tag_text(app,"appname")))
                    .or_else(||field("sourceusername"))})
        }
        "card" | "location" | "video" | "emoji" => {
            let nodes = elements(body)?;
            let tag = match kind {
                "card" => "msg",
                "video" => "videomsg",
                _ => kind,
            };
            let n = nodes.iter().find(|n| n.name == tag)?;
            let a = |k: &str| n.attribute(k);
            let num = |k: &str| a(k)?.parse::<u64>().ok();
            let coord = |k: &str| a(k)?.parse::<f64>().ok();
            match kind {
                "location" => {
                    json!({"label":a("label"),"poiname":a("poiname"),"lat":coord("x").or_else(||coord("lat")),"lng":coord("y").or_else(||coord("lng"))})
                }
                "card" => {
                    json!({"nickname":a("nickname"),"username":a("username"),"alias":a("alias")})
                }
                "video" => {
                    json!({"duration_secs":num("playlength").or_else(||num("duration")),"size_bytes":num("length").or_else(||num("size"))})
                }
                _ => json!({"md5":a("md5"),"width":num("width"),"height":num("height")}),
            }
        }
        _ => return None,
    };
    let id = match kind {
        "link" => value["url"].as_str().and_then(content_id::article),
        "video_channel" => value["feed_id"].as_str().and_then(content_id::finder),
        "video_channel_live" => value["live_id"].as_str().and_then(content_id::live),
        _ => None,
    };
    if let Some(id) = id {
        value["content_id"] = Value::String(id);
    }
    value.as_object_mut()?.retain(|_, v| !v.is_null());
    (!value.as_object()?.is_empty()).then_some(value)
}

pub(crate) fn has_finder(body: &str) -> bool {
    // 引用和合并转发中的 XML 可能经过多次实体转义。
    body.match_indices(['f', 'F']).any(|(i, _)| {
        let Some(tag) = body.get(i..i + 10) else {
            return false;
        };
        (tag.eq_ignore_ascii_case("finderlive") || tag.eq_ignore_ascii_case("finderfeed"))
            && ["<", "lt;", "#60;", "#x3c;", "#x3C;"]
                .iter()
                .any(|prefix| body[..i].ends_with(prefix))
    })
}

fn snippet(text: &str, key: &str) -> Option<String> {
    if !text.to_lowercase().contains(key) {
        return None;
    }
    let safe = redact(text);
    let lower = safe.to_lowercase();
    let start = lower
        .find(key)
        .map(|i| lower[..i].chars().count().saturating_sub(40))
        .unwrap_or_default();
    Some(safe.chars().skip(start).take(160).collect())
}

pub(super) fn find(
    key: &str,
    only: bool,
    content: &str,
    body: &str,
    items: &[Value],
    meta: Option<&Value>,
) -> Option<(&'static str, String)> {
    let visible = if let Some(url) = meta.and_then(|v| v["url"].as_str()) {
        content
            .trim_end()
            .lines()
            .filter(|s| *s != url)
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        content.to_owned()
    };
    if let Some(s) = snippet(&visible, key) {
        return Some(("content", s));
    }
    for item in items {
        for k in ["content", "title", "filename", "sender", "time"] {
            if let Some(s) = item[k].as_str().and_then(|v| snippet(v, key)) {
                return Some(("forwarded", s));
            }
        }
    }
    if only {
        return None;
    }
    for v in meta
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|o| o.values())
    {
        let text = match v {
            Value::String(s) => s.clone(),
            _ => v.to_string(),
        };
        if let Some(s) = snippet(&text, key) {
            return Some(("meta", s));
        }
    }
    if has_finder(body) {
        return None;
    }
    snippet(body, key).map(|s| ("raw_xml", s))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn structured_metadata() {
        assert_eq!(meta("miniprogram","<appmsg><title>订单</title><weappinfo><appid>wx123</appid><username>demo</username></weappinfo></appmsg>"),
            Some(json!({"title":"订单","app_id":"wx123","username":"demo"})));
        assert!(meta("video_channel", "<finderFeed><bad>").is_none());
        let quote=meta("quote","<refermsg><displayname>A</displayname><content>hey</content><svrid>123</svrid></refermsg>").unwrap();
        assert_eq!(
            quote,
            json!({"display_name":"A","content":"hey","server_id":123})
        );
        let link = meta(
            "link",
            "<title>A</title><des>D</des><url>https://example.invalid</url><appname>B</appname>",
        )
        .unwrap();
        assert_eq!(link["source"], "B");
        assert_eq!(link["desc"], "D");
        assert_eq!(
            meta("location", "<location label='L' poiname='P' x='1' y='2'/>"),
            Some(json!({"label":"L","poiname":"P","lat":1.0,"lng":2.0}))
        );
        assert_eq!(
            meta("card", "<msg nickname='A' username='B' alias='C'/>"),
            Some(json!({"nickname":"A","username":"B","alias":"C"}))
        );
        assert_eq!(
            meta(
                "video",
                "<msg><videomsg playlength='9' length='300'/></msg>"
            ),
            Some(json!({"duration_secs":9,"size_bytes":300}))
        );
        assert_eq!(
            meta("emoji", "<emoji md5='abc' width='3' height='5'/>"),
            Some(json!({"md5":"abc","width":3,"height":5}))
        );
        assert!(meta("emoji", "<bad>").is_none());
    }
    #[test]
    fn nested_live_xml_is_not_a_forwarded_summary() {
        let items = forwarded("<recorditem><datalist><dataitem><content><![CDATA[<finderLive><url>secret</url></finderLive>]]></content></dataitem></datalist></recorditem>");
        assert_eq!(items.len(), 1);
        assert!(items[0]["content"].is_null());
        assert!(!has_finder("讨论 finderLive 字段"));
        assert!(!has_finder("x;finderFeed"));
        assert!(has_finder("&amp;lt;finderLive&amp;gt;"));
        assert!(has_finder("&#60;finderFeed>"));
        assert_eq!(
            meta(
                "video_channel",
                "<finderFeed><objectId>0</objectId><id>42</id></finderFeed>"
            )
            .unwrap()["content_id"],
            "finder:42"
        );
    }

    #[test]
    fn escaped_forwarded_xml() {
        let items=forwarded("<recorditem>&lt;datalist&gt;&lt;dataitem datatype=&quot;1&quot;&gt;&lt;datadesc&gt;ok&lt;/datadesc&gt;&lt;/dataitem&gt;&lt;/datalist&gt;</recorditem>");
        assert_eq!(items[0]["content"], "ok");
    }
}
