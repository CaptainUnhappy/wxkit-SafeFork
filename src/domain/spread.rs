use super::{
    articles, content_id, favorite,
    message::{self, Kind, Message},
    sns, Databases,
};
use crate::cli::contact_book_or_empty;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

#[derive(clap::Subcommand)]
pub enum Command {
    /// 按群数、会话数、分享人数、消息数、最近分享时间降序排列
    Top {
        #[command(flatten)]
        range: Range,
        /// 统计的内容类型，video_channel 也接受 video-channel
        #[arg(long, value_enum, default_value = "all")]
        kind: ContentKind,
        /// 匹配任一分享卡片的标题、描述或作者，忽略大小写
        #[arg(long)]
        keyword: Option<String>,
        /// 最少群数，2 限定跨群分享，0 包含仅在私聊出现的内容
        #[arg(long, default_value_t = 1)]
        min_groups: usize,
        /// 最多返回的内容数
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// 按内容标识查看各会话的出现次数和时间
    Show {
        #[command(flatten)]
        range: Range,
        #[command(flatten)]
        target: Target,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum ContentKind {
    All,
    Article,
    #[value(name = "video_channel", alias = "video-channel")]
    VideoChannel,
    Live,
}

impl ContentKind {
    fn kinds(self) -> &'static [Kind] {
        match self {
            Self::All => &[Kind::Link, Kind::VideoChannel, Kind::VideoChannelLive],
            Self::Article => &[Kind::Link],
            Self::VideoChannel => &[Kind::VideoChannel],
            Self::Live => &[Kind::VideoChannelLive],
        }
    }
}

#[derive(clap::Args)]
pub struct Range {
    /// 分享起始时间（含），支持日期、时间或 Unix 秒
    #[arg(long, allow_negative_numbers = true)]
    since: Option<String>,
    /// 分享截止时间（含），仅填日期时包含当天
    #[arg(long, allow_negative_numbers = true)]
    until: Option<String>,
    /// 日期时区偏移，如 +08:00
    #[arg(long, allow_hyphen_values = true)]
    tz: Option<String>,
}

#[derive(clap::Args)]
#[group(required = true, multiple = false)]
pub struct Target {
    /// 公众号文章链接
    #[arg(long)]
    url: Option<String>,
    /// 视频号作品 ID
    #[arg(long)]
    feed_id: Option<String>,
    /// 视频号直播 ID
    #[arg(long)]
    live_id: Option<String>,
    /// spread top 返回的统一标识
    #[arg(long)]
    content_id: Option<String>,
}

impl Target {
    fn id(&self) -> Result<String> {
        self.url
            .as_deref()
            .and_then(content_id::article)
            .or_else(|| content_id::finder(self.feed_id.as_deref()?))
            .or_else(|| content_id::live(self.live_id.as_deref()?))
            .or_else(|| content_id::parse(self.content_id.as_deref()?))
            .context("请提供有效的公众号文章链接、作品 ID、直播 ID 或统一内容标识")
    }
}

#[derive(Default)]
struct Times {
    message_count: usize,
    first_seen: Option<i64>,
    last_seen: Option<i64>,
}

impl Times {
    fn add(&mut self, time: i64) {
        self.message_count += 1;
        self.first_seen = Some(self.first_seen.map_or(time, |t| t.min(time)));
        self.last_seen = self.last_seen.max(Some(time));
    }

    fn merge(&mut self, other: Self) {
        self.message_count += other.message_count;
        self.first_seen = self.first_seen.into_iter().chain(other.first_seen).min();
        self.last_seen = self.last_seen.max(other.last_seen);
    }
}

#[derive(Default)]
struct Stats {
    times: Times,
    chats: HashMap<String, Times>,
    senders: HashSet<String>,
    groups: usize,
    matched: bool,
    title: Option<(i64, String)>,
    author: Option<(i64, String)>,
    url: Option<(i64, String)>,
    feed_id: Option<(i64, String)>,
    nonce: Option<(i64, String)>,
}

#[derive(Default)]
struct Part {
    entries: HashMap<String, Stats>,
    decode_errors: usize,
    missing_ids: usize,
}

impl Stats {
    fn add(&mut self, share: Message, keyword: Option<&str>) {
        let Some(m) = share.meta else { return };
        let field = |key: &str| m[key].as_str().filter(|s| !s.is_empty());
        let title = field("title").or_else(|| field("desc"));
        let author = field("author").or_else(|| field("source"));
        self.matched |= keyword.is_none_or(|key| {
            [title, field("desc"), author]
                .into_iter()
                .flatten()
                .any(|s| s.to_lowercase().contains(key))
        });
        // 每个字段分别取最新非空值，分片和行都不保证按时间读取。
        let time = share.create_time;
        let fill = |slot: &mut Option<(i64, String)>, value: Option<&str>| {
            if let Some(s) = value {
                if slot
                    .as_ref()
                    .is_none_or(|(t, old)| (time, s) > (*t, old.as_str()))
                {
                    *slot = Some((time, s.to_owned()));
                }
            }
        };
        fill(&mut self.title, title);
        fill(&mut self.author, author);
        fill(&mut self.feed_id, field("feed_id"));
        fill(&mut self.nonce, field("object_nonce_id"));
        fill(&mut self.url, field("url"));
        self.times.add(time);
        self.senders.extend(share.sender_username);
        let group = share.chat_username.ends_with("@chatroom");
        let chat = self.chats.entry(share.chat_username).or_default();
        self.groups += usize::from(group && chat.message_count == 0);
        chat.add(time);
    }

    fn merge(&mut self, other: Self) {
        self.times.merge(other.times);
        self.senders.extend(other.senders);
        for (name, times) in other.chats {
            let group = name.ends_with("@chatroom");
            let chat = self.chats.entry(name).or_default();
            self.groups += usize::from(group && chat.message_count == 0);
            chat.merge(times);
        }
        self.matched |= other.matched;
        self.title = self.title.take().max(other.title);
        self.author = self.author.take().max(other.author);
        self.url = self.url.take().max(other.url);
        self.feed_id = self.feed_id.take().max(other.feed_id);
        self.nonce = self.nonce.take().max(other.nonce);
    }

    fn rank(&self) -> impl Ord {
        Reverse((
            self.groups,
            self.chats.len(),
            self.senders.len(),
            self.times.message_count,
            self.times.last_seen,
        ))
    }
}

pub fn run(dbs: &Databases<'_>, cmd: &Command) -> Result<Value> {
    let (range, kind, keyword, min_groups, limit, target) = match cmd {
        Command::Top {
            range,
            kind,
            keyword,
            min_groups,
            limit,
        } => (
            range,
            *kind,
            keyword.as_deref().map(str::to_lowercase),
            *min_groups,
            *limit,
            None,
        ),
        Command::Show { range, target } => {
            let id = target.id()?;
            let kind = if id.starts_with("live:") {
                ContentKind::Live
            } else if id.starts_with("finder:") {
                ContentKind::VideoChannel
            } else {
                ContentKind::Article
            };
            (range, kind, None, 0, 1, Some(id))
        }
    };
    let tz = range.tz.as_deref();
    let bounds = message::time_range_in_offset(range.since.as_deref(), range.until.as_deref(), tz)?;
    let book = contact_book_or_empty(dbs);
    let (parts, skipped) = message::analyze(
        dbs,
        &book,
        &[],
        bounds,
        kind.kinds(),
        |part: &mut Part, m: Message| {
            part.decode_errors += usize::from(m.decode_error);
            let Some(id) = m.meta.as_ref().and_then(|v| v["content_id"].as_str()) else {
                if !m.decode_error && m.msg_type != "link" {
                    part.missing_ids += 1;
                }
                return;
            };
            if target.as_ref().is_none_or(|t| t == id) {
                part.entries
                    .entry(id.to_owned())
                    .or_default()
                    .add(m, keyword.as_deref());
            }
        },
    )?;
    let mut map = HashMap::<String, Stats>::new();
    let mut decode_errors = 0;
    let mut missing_ids = 0;
    for part in parts {
        decode_errors += part.decode_errors;
        missing_ids += part.missing_ids;
        for (id, stats) in part.entries {
            match map.entry(id) {
                std::collections::hash_map::Entry::Occupied(mut e) => e.get_mut().merge(stats),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(stats);
                }
            }
        }
    }
    if let Some(id) = &target {
        map.entry(id.clone()).or_default().matched = true;
    }
    let mut ranked: Vec<_> = map
        .into_iter()
        .filter(|(_, s)| s.groups >= min_groups && s.matched)
        .collect();
    let total_matched = ranked.len();
    let compare =
        |(a, x): &(String, Stats), (b, y): &(String, Stats)| x.rank().cmp(&y.rank()).then(a.cmp(b));
    if limit < ranked.len() {
        ranked.select_nth_unstable_by(limit, compare);
    }
    ranked.truncate(limit);
    ranked.sort_unstable_by(compare);

    let mut warnings = Vec::new();
    if !skipped.is_empty() {
        warnings.push("消息分片不完整，统计仅覆盖可读分片".to_owned());
    }
    if decode_errors > 0 {
        warnings.push(format!(
            "有 {decode_errors} 条卡片消息正文解码异常，分享次数可能不完整"
        ));
    }
    if missing_ids > 0 {
        warnings.push(format!(
            "有 {missing_ids} 条视频号或直播卡片缺少有效标识，未计入统计"
        ));
    }
    let ids: HashSet<_> = ranked.iter().map(|(id, _)| id.as_str()).collect();
    let check_articles = ids.iter().any(|id| id.starts_with("mp:"));
    let (pushed, pushes) = if check_articles {
        articles::matching_pushes(dbs, &book, &ids)
    } else {
        Default::default()
    };
    let push_errors: usize = pushes.shards.iter().map(|s| s.stats.decode_errors).sum();
    let complete = pushes.shards_read > 0 && pushes.skipped_shards.is_empty() && push_errors == 0;
    if check_articles && !complete {
        warnings.push("公众号推送缺失或未能完整读取，未命中的文章状态未知".to_owned());
    }
    let mut favorites = HashMap::new();
    let mut fav_errors = 0;
    let check_favorites = ids.iter().any(|id| !id.starts_with("live:"));
    let fav = check_favorites
        && favorite::visit(
            dbs,
            &book,
            &favorite::Query {
                kind: "all",
                keyword: None,
                since: None,
                until: None,
                limit: usize::MAX,
                offset: 0,
                raw: false,
            },
            |item| {
                fav_errors += usize::from(item.parse_error);
                if let Some(id) = item.content_id.filter(|id| ids.contains(id.as_str())) {
                    favorites
                        .entry(id)
                        .or_insert((item.url, item.meta, item.title));
                }
                Ok(())
            },
        )
        .is_ok();
    if check_favorites && !fav {
        warnings.push("收藏库不可读，收藏状态未知".to_owned());
    } else if fav_errors > 0 {
        warnings.push(format!(
            "有 {fav_errors} 条收藏无法解析，未命中的收藏状态未知"
        ));
    }
    let check_sns = !ids.is_empty();
    let sns = if check_sns {
        dbs.read(sns::DB, |db| sns::content_counts(db, &ids)).ok()
    } else {
        None
    };
    match &sns {
        None if check_sns => warnings.push("朋友圈缓存不可读，动态数未知".to_owned()),
        Some((_, n)) if *n > 0 => {
            warnings.push(format!("朋友圈缓存有 {n} 条动态无法解析，仅统计可读动态"))
        }
        _ => {}
    }
    let total = dbs
        .dbs
        .iter()
        .filter(|d| {
            d.category == "message" && crate::core::accounts::Scope::Chat.includes(&d.rel_path)
        })
        .count();
    let mut out = json!({
        "since":bounds.0,"until":bounds.1,"tz":message::timezone(tz)?,
        "skipped_shards":skipped.skipped_shards, "shard_errors":skipped.shard_errors, "warnings":warnings,
        "coverage":{
            "messages":{"shards_total":total,"shards_read":total-skipped.skipped_shards.len(),"decode_errors":decode_errors,"missing_ids":missing_ids},
            "articles":{"checked":check_articles,"shards_total":pushes.shards_total,"shards_read":pushes.shards_read,"skipped_shards":pushes.skipped_shards,"decode_errors":push_errors},
            "favorites":{"checked":check_favorites,"readable":check_favorites.then_some(fav),"parse_errors":fav_errors},
            "sns":{"checked":check_sns,"readable":check_sns.then_some(sns.is_some()),"xml_errors":sns.as_ref().map(|(_,n)|n)}
        }
    });
    let mut items = Vec::new();
    for (id, stats) in ranked {
        let mut title = stats.title.map(|(_, v)| v);
        let mut author = stats.author.map(|(_, v)| v);
        let mut url = stats.url.map(|(_, v)| v);
        let mut nonce = stats.nonce.map(|(_, v)| v);
        let live = id.strip_prefix("live:");
        let feed = id.strip_prefix("finder:");
        let kind = if live.is_some() {
            "live"
        } else if feed.is_some() {
            "video_channel"
        } else {
            "article"
        };
        // 即使时间窗内没有分享，也能从本地推送或收藏补齐公开字段。
        if let Some(article) = pushed.get(&id) {
            title.get_or_insert_with(|| article.title.clone());
            author.get_or_insert_with(|| article.account.clone());
            url.get_or_insert_with(|| article.url.clone());
        }
        if let Some((link, meta, saved_title)) = favorites.get(&id).filter(|_| fav) {
            if !link.is_empty() {
                url.get_or_insert_with(|| link.clone());
            }
            if let Some(m) = meta {
                title = title.or_else(|| {
                    m["title"]
                        .as_str()
                        .or_else(|| m["desc"].as_str())
                        .map(str::to_owned)
                });
                author = author.or_else(|| m["author"].as_str().map(str::to_owned));
                nonce = nonce.or_else(|| m["object_nonce_id"].as_str().map(str::to_owned));
            }
            if !saved_title.is_empty() {
                title.get_or_insert_with(|| saved_title.clone());
            }
        }
        let in_articles = pushed.contains_key(&id);
        let saved = favorites.contains_key(&id);
        let mut row = json!({
            "message_count":stats.times.message_count,"first_seen":stats.times.first_seen,"last_seen":stats.times.last_seen,
            "content_id":id,"kind":kind,"title":title,"author":author,
            "group_count":stats.groups,"chat_count":stats.chats.len(),"sender_count":stats.senders.len(),
            "in_articles":(kind == "article" && (complete || in_articles)).then_some(in_articles),
            "is_favorited":(live.is_none() && fav && (saved || fav_errors == 0)).then_some(saved),
            "sns_post_count":sns.as_ref().and_then(|(counts,errors)| counts.get(&id).copied().or_else(||(*errors == 0).then_some(0))),
        });
        if kind == "article" {
            if let Command::Show { target, .. } = cmd {
                url = url.or_else(|| target.url.clone());
            }
            row["url"] = json!(url.as_deref().and_then(content_id::public_url));
        } else {
            row["feed_id"] =
                json!(feed.or_else(|| stats.feed_id.as_ref().map(|(_, v)| v.as_str())));
            row["object_nonce_id"] = json!(nonce);
            if let Some(live) = live {
                row["live_id"] = json!(live);
            }
        }
        if target.is_some() {
            let mut chats: Vec<_> = stats.chats.into_iter().collect();
            chats.sort_unstable_by(|(a, x), (b, y)| x.first_seen.cmp(&y.first_seen).then(a.cmp(b)));
            row["chats"] = Value::Array(chats.into_iter().map(|(chat,t)| json!({
                "chat_username":chat,"chat_name":book.name(&chat),"is_group":chat.ends_with("@chatroom"),
                "message_count":t.message_count,"first_seen":t.first_seen,"last_seen":t.last_seen
            })).collect());
            out.as_object_mut()
                .unwrap()
                .append(row.as_object_mut().unwrap());
        } else {
            items.push(row);
        }
    }
    if target.is_none() {
        out["total_matched"] = json!(total_matched);
        out["truncated"] = json!(total_matched > items.len());
        out["items"] = Value::Array(items);
    }
    Ok(out)
}
