use super::{contacts, messages, zstd, Fixture, ROOM};
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::json;

const FEED: &str = "<finderFeed><objectId>18446744073709551615</objectId><objectNonceId>N1</objectNonceId><nickname>视频作者</nickname><desc>旅途</desc><mediaList><media><url>secret-stream</url><coverUrl>secret-cover</coverUrl><thumbUrl>secret-thumb</thumbUrl></media></mediaList></finderFeed>";
const LIVE: &str = "<finderLive><finderObjectID>987</finderObjectID><finderLiveID>18446744073709551615</finderLiveID><finderNonceID>N2</finderNonceID><finderUsername>host</finderUsername><nickname>主播</nickname><desc>直播</desc><liveStatus>1</liveStatus><replayStatus>0</replayStatus><url>secret-stream</url><coverUrl>secret-cover</coverUrl></finderLive>";
const URL: &str = "https://mp.weixin.qq.com/s?__biz=ABC%3D&mid=001&idx=2&scene=12";
const ARTICLE: &str = "<appmsg><type>5</type><title>WorkBuddy</title><sourcedisplayname>周报</sourcedisplayname><url>http://mp.weixin.qq.com/s?idx=2&amp;__biz=ABC=&amp;mid=1&amp;token=secret-query</url></appmsg>";
const OTHER: &str = "other@chatroom";

#[test]
fn spread_preserves_article_links_and_does_not_leak_tokens() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("message/message_0.db", true, |db| cards(db, true))?;
    f.db("favorite/favorite.db", true, |db| {
        favorites(db)?;
        let xml = "<favitem><finderFeed/><source><link>https://mp.weixin.qq.com/s/empty?token=secret-query</link></source><pagetitle>已收藏文章</pagetitle></favitem>";
        db.execute("INSERT INTO fav_db_item(type,update_time,content) VALUES(5,101,?)",[xml])?;
        Ok(())
    })?;
    f.import()?;
    let links = f.json(&["messages", "search", "--type", "link"])?;
    assert!(!links.to_string().contains("secret-query"));
    let saved = f.json(&["favorites", "list", "--kind", "article"])?;
    assert!(!saved.to_string().contains("secret-query"));
    assert_eq!(saved[0]["content_id"], "mp:s:empty");
    let show = f.json(&["spread", "show", "--content-id", "mp:s:empty"])?;
    assert_eq!(show["is_favorited"], true);
    assert_eq!(show["title"], "已收藏文章");
    assert_eq!(show["url"], "https://mp.weixin.qq.com/s/empty");
    assert!(f
        .json(&["messages", "search", "--type", "link", "--raw"])?
        .to_string()
        .contains("secret-query"));
    f.assert_readonly()
}

#[test]
fn spread_distinguishes_incomplete_sources_and_limits() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("message/message_0.db", true, |db| {
        cards(db,true)?;
        db.execute(&format!("INSERT INTO Msg_{:x}(local_id,server_id,local_type,sort_seq,real_sender_id,create_time,message_content,WCDB_CT_message_content) VALUES(400,400,49,400,7,400,'broken',4)",md5::compute(ROOM)),[])?;
        Ok(())
    })?;
    f.db("favorite/favorite.db", true, |db| {
        favorites(db)?;
        db.execute(
            "INSERT INTO fav_db_item(type,update_time,content) VALUES(5,101,x'28b52ffd')",
            [],
        )?;
        Ok(())
    })?;
    f.db("message/biz_message_0.db",true,|db|{
        let table = format!("Msg_{:x}",md5::compute("gh_demo"));
        db.execute_batch(&format!("CREATE TABLE {table}(create_time,message_content); INSERT INTO {table} VALUES(1,x'28b52ffd')"))?;
        Ok(())
    })?;
    f.db("sns/sns.db",true,|db|{
        db.execute_batch("CREATE TABLE SnsTimeLine(tid,content); INSERT INTO SnsTimeLine VALUES(1,'<broken>')")?;
        let xml=format!("<TimelineObject><id>2</id><ContentObject><finderLive/>{FEED}</ContentObject></TimelineObject>");
        db.execute("INSERT INTO SnsTimeLine VALUES(2,?)",[xml])?;
        Ok(())
    })?;
    f.import()?;
    let top = f.json(&["spread", "top", "--limit", "1"])?;
    assert_eq!(top["total_matched"], 3);
    assert_eq!(top["truncated"], true);
    assert_eq!(top["coverage"]["messages"]["decode_errors"], 1);
    assert_eq!(top["coverage"]["articles"]["decode_errors"], 1);
    assert_eq!(top["coverage"]["favorites"]["parse_errors"], 1);
    assert_eq!(top["items"][0]["is_favorited"], true);
    assert_eq!(top["items"][0]["in_articles"], json!(null));
    assert_eq!(top["items"][0]["sns_post_count"], json!(null));
    let no = f.json(&["spread", "show", "--content-id", "mp:s:absent"])?;
    assert_eq!(no["is_favorited"], json!(null));
    let video = f.json(&["spread", "show", "--feed-id", "18446744073709551615"])?;
    assert_eq!(video["sns_post_count"], 1);
    assert_eq!(video["coverage"]["articles"]["checked"], false);
    assert!(!video["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("公众号")));
    f.assert_readonly()
}

#[test]
fn spread_uses_latest_nonempty_fields_even_when_latest_card_is_incomplete() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("message/message_0.db",true,|db|{
        messages(db,0)?;
        for (id,time,title) in [(201,10,"旧标题"),(202,30,""),(203,20,"新标题")] {
            let xml=format!("<appmsg><type>5</type><title>{title}</title><url>https://mp.weixin.qq.com/s/demo</url></appmsg>");
            db.execute(&format!("INSERT INTO Msg_{:x}(local_id,server_id,local_type,sort_seq,real_sender_id,create_time,message_content) VALUES(?1,?1,49,?1,7,?2,?3)",md5::compute(ROOM)),params![id,time,xml])?;
        }
        Ok(())
    })?;
    f.import()?;
    let top = f.json(&["spread", "top", "--keyword", "旧标题"])?;
    assert_eq!(top["items"][0]["title"], "新标题");
    assert_eq!(top["items"][0]["message_count"], 3);
    f.assert_readonly()
}

fn favorites(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE fav_db_item(local_id INTEGER PRIMARY KEY,type,update_time,content,fromusr,realchatname)")?;
    for (kind, body) in [
        (20, FEED.to_owned()),
        (20, "<finderFeed/>".to_owned()),
        (
            5,
            format!(
                "<source><link><![CDATA[{URL}]]></link></source><url>https://example.org</url>"
            ),
        ),
        (
            5,
            "<weburlitem><link>https://mp.weixin.qq.com/s/test</link></weburlitem>".to_owned(),
        ),
        (5, "<media><url>secret-media</url></media>".to_owned()),
        (5, FEED.to_owned()),
        (21, FEED.to_owned()),
    ] {
        db.execute(
            "INSERT INTO fav_db_item(type,update_time,content) VALUES(?1,100,?2)",
            params![kind, zstd(&format!("<favitem>{body}</favitem>"))],
        )?;
    }
    Ok(())
}

fn cards(db: &Connection, first: bool) -> Result<()> {
    messages(db, 2)?;
    db.execute_batch(&format!(
        "INSERT INTO Name2Id(rowid,user_name) VALUES(30,'{OTHER}');
        CREATE TABLE Msg_{:x} AS SELECT * FROM Msg_{:x} WHERE 0",
        md5::compute(OTHER),
        md5::compute(ROOM)
    ))?;
    let add = |chat: &str, id: i64, server: i64, sub: i64, sender: i64, xml: &str| -> Result<()> {
        db.execute(&format!("INSERT INTO Msg_{:x}(local_id,server_id,local_type,sort_seq,real_sender_id,create_time,message_content)
            VALUES(?1,?2,?3,?1,?4,?1,?5)",md5::compute(chat)),
            params![id,server,49 | (sub<<32),sender,zstd(xml)])?;
        Ok(())
    };
    add(ROOM, 201, 301, 5, 7, ARTICLE)?;
    add(ROOM, 202, 0, 5, 7, ARTICLE)?;
    if first {
        add(
            OTHER,
            203,
            301,
            5,
            21,
            &ARTICLE.replace("WorkBuddy", "另一标题"),
        )?;
        add("wxid_friend", 204, 304, 0, 999, ARTICLE)?;
        add(
            ROOM,
            205,
            305,
            63,
            7,
            &format!("<msg><appmsg>{LIVE}</appmsg></msg>"),
        )?;
        add(
            OTHER,
            206,
            306,
            0,
            7,
            &format!("<appmsg><type>63</type>{LIVE}</appmsg>"),
        )?;
        add(ROOM, 207, 307, 51, 7, &format!("<appmsg>{FEED}</appmsg>"))?;
        add(ROOM,208,308,0,7,&format!("<appmsg><refermsg><content><appmsg><type>63</type>{LIVE}</appmsg></content></refermsg></appmsg>"))?;
        add(ROOM,209,309,0,7,&format!("<appmsg><type>19</type><recorditem><datalist>{LIVE}</datalist></recorditem></appmsg>"))?;
        add(ROOM,210,310,5,7,"<appmsg><title>登录通知</title><url>https://mp.weixin.qq.com/cgi-bin/login</url></appmsg>")?;
        add(
            ROOM,
            211,
            311,
            5,
            7,
            "<appmsg><title>群邀请</title><url>https://weixin.qq.com/g/test</url></appmsg>",
        )?;
        add(
            ROOM,
            212,
            312,
            51,
            7,
            "<appmsg><finderFeed><objectId>0</objectId></finderFeed></appmsg>",
        )?;
    }
    Ok(())
}

#[test]
fn favorite_and_live_card_fields_are_public() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("favorite/favorite.db", true, favorites)?;
    f.db("message/message_0.db", true, |db| cards(db, true))?;
    f.import()?;
    let videos = f.json(&["favorites", "list", "--kind", "video_channel"])?;
    assert_eq!(videos.as_array().unwrap().len(), 3);
    for row in videos.as_array().unwrap() {
        assert_eq!(row["url"], "");
        assert_eq!(row["meta"]["feed_id"], "18446744073709551615");
        assert_eq!(row["meta"]["object_nonce_id"], "N1");
        assert_eq!(row["meta"]["author"], "视频作者");
        assert_eq!(row["title"], "旅途");
    }
    assert!(!f
        .json(&["favorites", "list"])?
        .to_string()
        .contains("secret-"));
    let articles = f.json(&["favorites", "list", "--kind", "article"])?;
    assert_eq!(articles[0]["content_id"], "mp:s:test");
    assert_eq!(articles[1]["url"], URL);
    assert_eq!(articles[1]["content_id"], "mp:ABC=:1:2");

    f.json(&["index", "build", "--with-fts"])?;
    for key in [
        "live:18446744073709551615",
        "finder:18446744073709551615",
        "mp:ABC=:1:2",
        "secret-stream",
    ] {
        let indexed = f.json(&["messages", "search", key])?;
        let direct = f.json(&["messages", "search", key, "--no-index"])?;
        assert_eq!(indexed["search_engine"], "fts_index");
        assert_eq!(indexed["messages"], direct["messages"]);
        assert_eq!(
            indexed["messages"].as_array().unwrap().is_empty(),
            key == "secret-stream"
        );
    }

    for kind in ["video-channel-live", "video_channel_live"] {
        let result = f.json(&["messages", "search", "--type", kind])?;
        assert!(!result.to_string().contains("secret-"));
        assert_eq!(result["messages"].as_array().unwrap().len(), 2);
        for m in result["messages"].as_array().unwrap() {
            assert_eq!(m["msg_type"], "video_channel_live");
            assert_eq!(
                m["meta"],
                json!({"feed_id":"987","live_id":"18446744073709551615",
                "object_nonce_id":"N2","author":"主播","username":"host","desc":"直播",
                "live_status":"1","replay_status":"0","content_id":"live:18446744073709551615"})
            );
        }
    }
    for kind in ["quote", "chat-history"] {
        let result = f.json(&["messages", "search", "--type", kind])?;
        assert_eq!(result["messages"].as_array().unwrap().len(), 1);
        assert!(!result.to_string().contains("secret-"));
    }
    assert!(f.json(&[
        "messages",
        "search",
        "--type",
        "video-channel-live",
        "--raw"
    ])?["messages"][0]["raw"]
        .as_str()
        .unwrap()
        .contains("secret-stream"));
    assert_eq!(
        f.json(&[
            "messages",
            "search",
            "secret-stream",
            "--type",
            "video-channel-live"
        ])?["messages"],
        json!([])
    );
    f.assert_readonly()
}

#[test]
fn spread_top_and_show_join_local_sources() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("contact/contact.db", true, contacts)?;
    f.db("message/message_0.db", true, |db| cards(db, true))?;
    f.db("message/message_1.db", true, |db| cards(db, false))?;
    f.db("message/message_2.db", false, |db| cards(db, true))?;
    f.db("favorite/favorite.db", true, favorites)?;
    f.db("message/biz_message_0.db", true, |db| {
        let table = format!("Msg_{:x}", md5::compute("gh_demo"));
        db.execute_batch(&format!(
            "CREATE TABLE {table}(create_time,message_content)"
        ))?;
        db.execute(&format!("INSERT INTO {table} VALUES(10,?)"), [ARTICLE])?;
        Ok(())
    })?;
    f.db("sns/sns.db",true,|db|{
        db.execute_batch("CREATE TABLE SnsTimeLine(tid,user_name,content,pack_info_buf)")?;
        let link = format!("<contentUrl><![CDATA[{URL}]]></contentUrl>");
        for (id,body) in [(1,link.as_str()),(1,&link),(2,&link),(3,FEED),(4,LIVE)] {
            let xml=format!("<TimelineObject><id>{id}</id><createTime>99</createTime><ContentObject>{body}</ContentObject></TimelineObject>");
            db.execute("INSERT INTO SnsTimeLine(tid,content) VALUES(?,?)",params![id,xml])?;
        }
        Ok(())
    })?;
    f.import()?;
    assert_eq!(
        f.json(&["spread", "top"])?["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let result = f.json(&["spread", "top", "--min-groups", "2"])?;
    assert!(!f
        .json(&["articles", "list"])?
        .to_string()
        .contains("secret-query"));
    assert_eq!(result["skipped_shards"], json!(["message/message_2.db"]));
    assert_eq!(result["coverage"]["messages"]["shards_read"], 2);
    assert!(!result.to_string().contains("secret-"));
    assert_eq!(result["items"].as_array().unwrap().len(), 2);
    let row = &result["items"][0];
    assert_eq!(row["content_id"], "mp:ABC=:1:2");
    assert_eq!(row["group_count"], 2);
    assert_eq!(row["chat_count"], 3);
    assert_eq!(row["sender_count"], 2);
    assert_eq!(row["message_count"], 5);
    assert_eq!(row["first_seen"], 201);
    assert_eq!(row["last_seen"], 204);
    assert_eq!(row["in_articles"], true);
    assert_eq!(row["is_favorited"], true);
    assert_eq!(row["sns_post_count"], 2);
    assert_eq!(row["author"], "周报");
    assert_eq!(result["items"][1]["kind"], "live");
    assert_eq!(
        f.json(&["spread", "top", "--keyword", "workbuddy", "--limit", "1"])?["items"],
        json!([row])
    );
    assert_eq!(
        f.json(&[
            "spread",
            "top",
            "--kind",
            "video-channel",
            "--min-groups",
            "1"
        ])?["items"][0]["is_favorited"],
        true
    );
    let show = f.json(&["spread", "show", "--url", URL])?;
    assert_eq!(
        show,
        f.json(&["spread", "show", "--content-id", "mp:ABC=:1:2"])?
    );
    assert_eq!(show["chats"][0]["message_count"], 3);
    assert_eq!(show["chats"][1]["first_seen"], 203);
    assert_eq!(show["chats"][2]["is_group"], false);
    assert!(show.get("messages").is_none());
    let limited = f.json(&[
        "spread", "show", "--url", URL, "--since", "202", "--until", "203", "--tz", "UTC",
    ])?;
    assert_eq!(limited["message_count"], 3);
    assert_eq!(limited["sns_post_count"], 2);
    let outside = f.json(&[
        "spread",
        "show",
        "--content-id",
        "mp:ABC=:1:2",
        "--until",
        "100",
    ])?;
    assert_eq!(outside["message_count"], 0);
    assert_eq!(outside["chats"], json!([]));
    assert_eq!(outside["title"], "WorkBuddy");
    assert!(outside["first_seen"].is_null());
    assert!(!outside.to_string().contains("secret-"));
    let saved = f.json(&[
        "spread",
        "show",
        "--feed-id",
        "18446744073709551615",
        "--since",
        "300",
    ])?;
    assert_eq!(saved["message_count"], 0);
    assert_eq!(saved["object_nonce_id"], "N1");
    assert_eq!(saved["author"], "视频作者");
    for (flag, kind, nonce) in [
        ("--feed-id", "video_channel", "N1"),
        ("--live-id", "live", "N2"),
    ] {
        let item = f.json(&["spread", "show", flag, "18446744073709551615"])?;
        assert_eq!(item["kind"], kind);
        assert_eq!(item["object_nonce_id"], nonce);
        assert_eq!(item["sns_post_count"], 1);
        assert!(item["in_articles"].is_null());
        if kind == "live" {
            assert!(item["is_favorited"].is_null());
            assert_eq!(item["coverage"]["favorites"]["checked"], false);
        }
    }
    f.assert_readonly()
}

#[test]
fn spread_missing_sources_are_unknown() -> Result<()> {
    let mut f = Fixture::new()?;
    f.db("message/message_0.db", true, |db| cards(db, true))?;
    f.db("sns/sns.db", false, |db| {
        db.execute_batch("CREATE TABLE SnsTimeLine(tid,content)")?;
        Ok(())
    })?;
    f.import()?;
    let result = f.json(&["spread", "top", "--min-groups", "0"])?;
    let empty = f.json(&["spread", "top", "--limit", "0"])?;
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["truncated"], true);
    for source in ["articles", "sns", "favorites"] {
        assert_eq!(empty["coverage"][source]["checked"], false);
    }
    assert_eq!(result["items"].as_array().unwrap().len(), 3);
    for k in ["sns_post_count", "is_favorited", "in_articles"] {
        assert_eq!(result["items"][0].get(k), Some(&json!(null)));
    }
    assert_eq!(result["coverage"]["sns"]["readable"], false);
    assert!(!result["warnings"].as_array().unwrap().is_empty());
    assert!(!f
        .run(&["spread", "show", "--live-id", "1", "--feed-id", "2"])?
        .status
        .success());
    assert!(!f
        .run(&[
            "spread",
            "show",
            "--url",
            "https://mp.weixin.qq.com/tp/ad_detail_info"
        ])?
        .status
        .success());
    f.assert_readonly()
}
