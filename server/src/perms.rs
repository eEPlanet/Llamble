use crate::error::{ApiResult, AppError};
use crate::models::Channel;
use sqlx::SqlitePool;

pub const VIEW: i64 = 1 << 0;
pub const SEND: i64 = 1 << 1;
pub const ATTACH: i64 = 1 << 2;
pub const EMBED_LINKS: i64 = 1 << 3;
pub const REACT: i64 = 1 << 4;
pub const MANAGE_MESSAGES: i64 = 1 << 5;
pub const MANAGE_CHANNELS: i64 = 1 << 6;
pub const MANAGE_ROLES: i64 = 1 << 7;
pub const MANAGE_GUILD: i64 = 1 << 8;
pub const CREATE_INVITE: i64 = 1 << 9;
pub const KICK: i64 = 1 << 10;
pub const BAN: i64 = 1 << 11;
pub const CONNECT: i64 = 1 << 12;
pub const SPEAK: i64 = 1 << 13;
pub const VIDEO: i64 = 1 << 14;
pub const MENTION_EVERYONE: i64 = 1 << 15;
/// post news on the server's board ("news people")
pub const POST_NEWS: i64 = 1 << 16;
/// add messages and recordings to the server's Highlights
pub const ADD_HIGHLIGHTS: i64 = 1 << 17;
/// run a Watch Party: play, pause, skip and remove anything in the queue
pub const WATCH_RUN: i64 = 1 << 18;
/// lock and unlock rooms on the fly (nobody new can come in)
pub const LOCK_SPACES: i64 = 1 << 19;
pub const ADMINISTRATOR: i64 = 1 << 30;
pub const ALL: i64 = (1 << 31) - 1;

pub const DEFAULT_EVERYONE: i64 =
    VIEW | SEND | ATTACH | EMBED_LINKS | REACT | CREATE_INVITE | CONNECT | SPEAK | VIDEO | ADD_HIGHLIGHTS;

/// Effective guild-level permissions for a user. Returns 0 if not a member. A restricted
/// member's limits are taken off last, whatever their roles say.
pub async fn guild_perms(pool: &SqlitePool, guild_id: &str, user_id: &str) -> ApiResult<i64> {
    let (p, owner) = role_perms(pool, guild_id, user_id).await?;
    Ok(crate::restrict::mask_guild(guild_id, user_id, owner, p))
}

async fn role_perms(pool: &SqlitePool, guild_id: &str, user_id: &str) -> ApiResult<(i64, bool)> {
    let owner: Option<String> = sqlx::query_scalar("SELECT owner_id FROM guilds WHERE id = ?")
        .bind(guild_id)
        .fetch_optional(pool)
        .await?;
    let Some(owner) = owner else { return Err(AppError::not_found()) };
    if owner == user_id {
        return Ok((ALL, true));
    }
    let is_member: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM members WHERE guild_id = ? AND user_id = ?")
            .bind(guild_id)
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    if is_member.is_none() {
        return Ok((0, false));
    }
    // @everyone role has id == guild id
    let everyone: i64 = sqlx::query_scalar("SELECT permissions FROM roles WHERE id = ?")
        .bind(guild_id)
        .fetch_optional(pool)
        .await?
        .unwrap_or(DEFAULT_EVERYONE);
    let extra: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT r.permissions, r.deny FROM member_roles mr JOIN roles r ON r.id = mr.role_id
         WHERE mr.guild_id = ? AND mr.user_id = ?",
    )
    .bind(guild_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let p = extra.iter().fold(everyone, |a, (b, _)| a | b);
    if p & ADMINISTRATOR != 0 {
        return Ok((ALL, false));
    }
    // Guest-style roles take things away (viewing always stays)
    let deny = extra.iter().fold(0, |a, (_, d)| a | d) & !VIEW;
    Ok((p & !deny, false))
}

pub async fn require_guild(pool: &SqlitePool, guild_id: &str, user_id: &str, need: i64) -> ApiResult<i64> {
    let p = guild_perms(pool, guild_id, user_id).await?;
    if p & VIEW == 0 {
        return Err(AppError::not_found());
    }
    if p & need != need {
        return Err(AppError::forbidden());
    }
    Ok(p)
}

/// Permissions in a channel (guild channel or DM). DMs grant normal chat perms to participants.
pub async fn channel_perms(pool: &SqlitePool, ch: &Channel, user_id: &str) -> ApiResult<i64> {
    let p = own_perms(pool, ch, user_id).await?;
    Ok(crate::features::mask_channel(pool, ch, p).await)
}

/// The same, before what the whole instance has turned off (features.rs) is taken away.
async fn own_perms(pool: &SqlitePool, ch: &Channel, user_id: &str) -> ApiResult<i64> {
    let p = space_perms(pool, ch, user_id).await?;
    Ok(crate::restrict::mask_channel(pool, ch, user_id, p).await)
}

/// The refusal when `need` isn't there: says so when it's the instance that turned it off.
pub async fn refusal(pool: &SqlitePool, ch: &Channel, user_id: &str, need: i64, plain: AppError) -> AppError {
    let had = own_perms(pool, ch, user_id).await.unwrap_or(0);
    match crate::features::why(pool, ch, had, need).await {
        Some(w) => AppError::forbidden_msg(w),
        None => plain,
    }
}

async fn space_perms(pool: &SqlitePool, ch: &Channel, user_id: &str) -> ApiResult<i64> {
    match &ch.guild_id {
        Some(g) => {
            let p = guild_perms(pool, g, user_id).await?;
            // a private space: only its chosen people and roles (and whoever manages spaces)
            if ch.access == "private" && p & (MANAGE_CHANNELS | ADMINISTRATOR) == 0 && !in_private_space(pool, &ch.id, g, user_id).await {
                return Ok(0);
            }
            Ok(p)
        }
        None => {
            let ok: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM dm_members WHERE channel_id = ? AND user_id = ?")
                    .bind(&ch.id)
                    .bind(user_id)
                    .fetch_optional(pool)
                    .await?;
            Ok(if ok.is_some() {
                VIEW | SEND | ATTACH | EMBED_LINKS | REACT | CONNECT | SPEAK | VIDEO
            } else {
                0
            })
        }
    }
}

pub async fn require_channel(pool: &SqlitePool, ch: &Channel, user_id: &str, need: i64) -> ApiResult<i64> {
    let p = channel_perms(pool, ch, user_id).await?;
    if p & VIEW == 0 {
        return Err(refusal(pool, ch, user_id, need, AppError::not_found()).await);
    }
    if !open_to(ch, p) {
        return Err(AppError::forbidden_msg("This space is locked right now."));
    }
    if p & need != need {
        return Err(refusal(pool, ch, user_id, need, AppError::forbidden()).await);
    }
    Ok(p)
}

/// A locked space can only be opened by staff (Lock spaces / Manage spaces).
pub fn open_to(ch: &Channel, p: i64) -> bool {
    !ch.locked || p & (LOCK_SPACES | MANAGE_CHANNELS) != 0
}

/// Is someone one of a private space's chosen people, or in one of its chosen roles.
pub async fn in_private_space(pool: &SqlitePool, channel_id: &str, guild_id: &str, user_id: &str) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM space_access a WHERE a.channel_id = ?1 AND ((a.kind = 'user' AND a.target = ?2)
         OR (a.kind = 'role' AND (a.target = ?3 OR EXISTS (SELECT 1 FROM member_roles mr WHERE mr.guild_id = ?3 AND mr.user_id = ?2 AND mr.role_id = a.target))))",
    )
    .bind(channel_id)
    .bind(user_id)
    .bind(guild_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .is_some()
}

/// Can this person see the space (its member access; the staff lock is separate).
pub async fn sees_space(pool: &SqlitePool, ch: &Channel, user_id: &str) -> bool {
    channel_perms(pool, ch, user_id).await.map(|p| p & VIEW != 0).unwrap_or(false)
}
