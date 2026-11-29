//! Shared placement writes for the availability routes.
//!
//! `availability.set` and `availability.chooseForSpace` both make one of the actor's items
//! available in exactly the chosen spaces. Node's `place` is one implementation for both; this
//! module is that implementation. The caller has already opened the transaction, verified what
//! its route needs as a tenant, and switched transaction-locally to the row-level-security system
//! context. Every age here mirrors `place` and its helpers in `apps/api/src/spaces/name-claims.ts`.
//!
//! The write is name-checked, home-resolved, and cascaded:
//! - requested spaces are deduplicated and the home follows Node's rule;
//! - a skill's name conflicts case-insensitively (through `ILIKE` with the raw name) and only
//!   where availability overlaps; an MCP server's slug conflicts exactly;
//! - availability rows are replaced, the home space is the item's `spaceId`, and a secret moves to
//!   the account scope once the item reaches more than one space;
//! - a plugin's child skills and servers follow its install, each with the same name checks,
//!   placement, and secret rule.
//!
//! Advisory locks use `pg_advisory_xact_lock(hashtextextended($1, 0))`, PostgreSQL's own 64-bit
//! hash, so Node and Rust lock the same key for an owner.

use sqlx::{Postgres, Transaction};

use crate::availability::{AvailabilityKind, SpaceAvailability};

/// Every setting is transaction-local; a pooled connection keeps none of them after commit.
const SET_TENANT_CONTEXT: &str = r#"SELECT set_config('app.space_id', $1, true),
       set_config('app.user_id', $2, true),
       set_config('app.rls_bypass', 'off', true),
       set_config('app.rls_bypass_key', '', true),
       set_config('app.vault_access_version', '1', true)"#;

const SET_SYSTEM_CONTEXT: &str = r#"SELECT set_config('app.space_id', '', true),
       set_config('app.user_id', '', true),
       set_config('app.rls_bypass', 'on', true),
       set_config('app.rls_bypass_key', $1, true),
       set_config('app.vault_access_version', '1', true)"#;

/// Node's `lockOwner`: one advisory transaction lock per owner and scope, named exactly as Node
/// names it.
const LOCK_OWNER: &str = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";

const OWN_SPACES: &str = r#"SELECT count(DISTINCT m."spaceId")::int8 AS members
FROM "space_members" m
JOIN "spaces" s ON s."id" = m."spaceId"
WHERE m."userId" = $1 AND m."spaceId" = ANY($2) AND s."deletingAt" IS NULL"#;

/// A same-named skill conflicts only where the new availability overlaps. The candidate's own
/// availability is its home plus its `agent_skill_spaces` rows. `ILIKE` with the raw name is
/// Prisma's `mode: "insensitive"`, so `_`, `%`, and `\` stay pattern characters exactly as Node
/// sends them.
const SKILL_NAME_TAKEN: &str = r#"SELECT EXISTS (
  SELECT 1 FROM "agent_skills" c
  WHERE c."userId" = $1 AND c."name" ILIKE $2 AND c."id" <> $3
    AND (c."allSpaces" OR $4 OR c."spaceId" = ANY($5)
         OR EXISTS (SELECT 1 FROM "agent_skill_spaces" a
                    WHERE a."skillId" = c."id" AND a."spaceId" = ANY($5)))
)"#;

const SERVER_NAME_TAKEN: &str = r#"SELECT EXISTS (
  SELECT 1 FROM "mcp_servers" c
  WHERE c."userId" = $1 AND c."slug" = $2 AND c."id" <> $3
    AND (c."allSpaces" OR $4 OR c."spaceId" = ANY($5)
         OR EXISTS (SELECT 1 FROM "mcp_server_spaces" a
                    WHERE a."serverId" = c."id" AND a."spaceId" = ANY($5)))
)"#;

const INSTALL_SKILLS: &str =
    r#"SELECT "id", "name" FROM "agent_skills" WHERE "installId" = $1 AND "userId" = $2"#;
const INSTALL_SERVERS: &str = r#"SELECT "id", "slug", "secretId" AS secret_id
FROM "mcp_servers" WHERE "installId" = $1 AND "userId" = $2"#;

const UPDATE_SKILL: &str = r#"UPDATE "agent_skills"
SET "spaceId" = $1, "allSpaces" = $2, "updatedAt" = now() WHERE "id" = $3"#;
const UPDATE_SERVER: &str = r#"UPDATE "mcp_servers"
SET "spaceId" = $1, "allSpaces" = $2, "updatedAt" = now() WHERE "id" = $3"#;
const UPDATE_INSTALL: &str =
    r#"UPDATE "capability_installs" SET "spaceId" = $1, "allSpaces" = $2 WHERE "id" = $3"#;

const DELETE_SKILL_SPACES: &str = r#"DELETE FROM "agent_skill_spaces" WHERE "skillId" = $1"#;
const DELETE_SERVER_SPACES: &str = r#"DELETE FROM "mcp_server_spaces" WHERE "serverId" = $1"#;
const DELETE_INSTALL_SPACES: &str =
    r#"DELETE FROM "capability_install_spaces" WHERE "installId" = $1"#;

const INSERT_SKILL_SPACES: &str = r#"INSERT INTO "agent_skill_spaces" ("skillId", "spaceId", "userId")
SELECT $1, space_id, $2 FROM unnest($3::text[]) AS space_id"#;
const INSERT_SERVER_SPACES: &str = r#"INSERT INTO "mcp_server_spaces" ("serverId", "spaceId", "userId")
SELECT $1, space_id, $2 FROM unnest($3::text[]) AS space_id"#;
const INSERT_INSTALL_SPACES: &str = r#"INSERT INTO "capability_install_spaces" ("installId", "spaceId", "userId")
SELECT $1, space_id, $2 FROM unnest($3::text[]) AS space_id"#;

const MOVE_SECRET: &str =
    r#"UPDATE "secrets" SET "spaceId" = $1 WHERE "id" = $2 AND "userId" = $3"#;

/// Why the placement did not change anything.
#[derive(Debug)]
pub enum SetError {
    /// The caller is not a live member of a requested space, or the item is not visible here.
    NotFound,
    /// A skill with the same name is visible in an overlapping space.
    SkillNameTaken,
    /// An MCP server with the same slug is visible in an overlapping space.
    ServerNameTaken,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for SetError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

/// One item to place, read either as this tenant (`availability.set`) or by owner as system
/// (`availability.chooseForSpace`). `name` is a skill's name or an MCP server's slug.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlaceItem {
    pub id: String,
    pub kind: AvailabilityKind,
    pub name: String,
    pub space_id: String,
    pub secret_id: Option<String>,
}

pub(crate) async fn set_tenant_context(
    transaction: &mut Transaction<'_, Postgres>,
    space_id: &str,
    user_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(SET_TENANT_CONTEXT)
        .bind(space_id)
        .bind(user_id)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

pub(crate) async fn set_system_context(
    transaction: &mut Transaction<'_, Postgres>,
    bypass_key: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(SET_SYSTEM_CONTEXT)
        .bind(bypass_key)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

/// Node's `assertOwnSpaces`: every requested space is one of the actor's and is not deleting.
pub(crate) async fn assert_own_spaces(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    space_ids: &[String],
) -> Result<(), SetError> {
    let requested = dedupe(space_ids);
    let members: i64 = sqlx::query_scalar(OWN_SPACES)
        .bind(user_id)
        .bind(&requested)
        .fetch_one(&mut **transaction)
        .await?;
    if usize::try_from(members).ok() != Some(requested.len()) {
        return Err(SetError::NotFound);
    }
    Ok(())
}

pub(crate) async fn lock_owner(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    scope: &str,
) -> Result<(), SetError> {
    let key = format!("{scope}:{user_id}");
    sqlx::query(LOCK_OWNER)
        .bind(key)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

/// Node's `place`. The caller has already switched to the system context.
pub(crate) async fn place(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    item: &PlaceItem,
    requested: &SpaceAvailability,
    actor_space_id: &str,
) -> Result<SpaceAvailability, SetError> {
    let space_ids = dedupe(&requested.space_ids);
    let home = if requested.all_spaces || space_ids.contains(&item.space_id) {
        item.space_id.clone()
    } else if space_ids.iter().any(|space_id| space_id == actor_space_id) {
        actor_space_id.to_string()
    } else {
        space_ids
            .first()
            .cloned()
            .unwrap_or_else(|| item.space_id.clone())
    };
    let availability = SpaceAvailability {
        all_spaces: requested.all_spaces,
        space_ids: std::iter::once(home.clone())
            .chain(space_ids.into_iter().filter(|space_id| space_id != &home))
            .collect(),
    };

    match item.kind {
        AvailabilityKind::Skill => {
            assert_name_free(
                transaction,
                AvailabilityKind::Skill,
                user_id,
                &item.name,
                &availability,
                &item.id,
            )
            .await?;
            apply_skill(transaction, user_id, &item.id, &home, &availability).await?;
        }
        AvailabilityKind::McpServer => {
            assert_name_free(
                transaction,
                AvailabilityKind::McpServer,
                user_id,
                &item.name,
                &availability,
                &item.id,
            )
            .await?;
            apply_server(
                transaction,
                user_id,
                &item.id,
                item.secret_id.as_deref(),
                &home,
                &availability,
            )
            .await?;
        }
        AvailabilityKind::Install => {
            let skills = sqlx::query(INSTALL_SKILLS)
                .bind(&item.id)
                .bind(user_id)
                .fetch_all(&mut **transaction)
                .await?;
            let servers = sqlx::query(INSTALL_SERVERS)
                .bind(&item.id)
                .bind(user_id)
                .fetch_all(&mut **transaction)
                .await?;
            use sqlx::Row;
            let mut child_skills = Vec::with_capacity(skills.len());
            for row in &skills {
                let id: String = row.try_get("id")?;
                let name: String = row.try_get("name")?;
                assert_name_free(
                    transaction,
                    AvailabilityKind::Skill,
                    user_id,
                    &name,
                    &availability,
                    &id,
                )
                .await?;
                child_skills.push(id);
            }
            let mut child_servers = Vec::with_capacity(servers.len());
            for row in &servers {
                let id: String = row.try_get("id")?;
                let slug: String = row.try_get("slug")?;
                let secret_id: Option<String> = row.try_get("secret_id")?;
                assert_name_free(
                    transaction,
                    AvailabilityKind::McpServer,
                    user_id,
                    &slug,
                    &availability,
                    &id,
                )
                .await?;
                child_servers.push((id, secret_id));
            }
            sqlx::query(UPDATE_INSTALL)
                .bind(&home)
                .bind(availability.all_spaces)
                .bind(&item.id)
                .execute(&mut **transaction)
                .await?;
            replace_install_spaces(transaction, user_id, &item.id, &home, &availability).await?;
            settle_secret(
                transaction,
                user_id,
                item.secret_id.as_deref(),
                &home,
                &availability,
            )
            .await?;
            for id in &child_skills {
                apply_skill(transaction, user_id, id, &home, &availability).await?;
            }
            for (id, secret_id) in &child_servers {
                apply_server(
                    transaction,
                    user_id,
                    id,
                    secret_id.as_deref(),
                    &home,
                    &availability,
                )
                .await?;
            }
        }
    }

    Ok(availability)
}

async fn assert_name_free(
    transaction: &mut Transaction<'_, Postgres>,
    kind: AvailabilityKind,
    user_id: &str,
    name: &str,
    availability: &SpaceAvailability,
    exclude_id: &str,
) -> Result<(), SetError> {
    lock_owner(transaction, user_id, &format!("names:{}", kind.as_str())).await?;
    let query = if kind == AvailabilityKind::Skill {
        SKILL_NAME_TAKEN
    } else {
        SERVER_NAME_TAKEN
    };
    let taken: bool = sqlx::query_scalar(query)
        .bind(user_id)
        .bind(name)
        .bind(exclude_id)
        .bind(availability.all_spaces)
        .bind(&availability.space_ids)
        .fetch_one(&mut **transaction)
        .await?;
    if !taken {
        return Ok(());
    }
    Err(match kind {
        AvailabilityKind::Skill => SetError::SkillNameTaken,
        _ => SetError::ServerNameTaken,
    })
}

async fn apply_skill(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    id: &str,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    sqlx::query(UPDATE_SKILL)
        .bind(home)
        .bind(availability.all_spaces)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    sqlx::query(DELETE_SKILL_SPACES)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    insert_spaces(
        transaction,
        INSERT_SKILL_SPACES,
        id,
        user_id,
        home,
        availability,
    )
    .await
}

async fn apply_server(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    id: &str,
    secret_id: Option<&str>,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    sqlx::query(UPDATE_SERVER)
        .bind(home)
        .bind(availability.all_spaces)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    sqlx::query(DELETE_SERVER_SPACES)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    insert_spaces(
        transaction,
        INSERT_SERVER_SPACES,
        id,
        user_id,
        home,
        availability,
    )
    .await?;
    settle_secret(transaction, user_id, secret_id, home, availability).await
}

async fn replace_install_spaces(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    id: &str,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    sqlx::query(DELETE_INSTALL_SPACES)
        .bind(id)
        .execute(&mut **transaction)
        .await?;
    insert_spaces(
        transaction,
        INSERT_INSTALL_SPACES,
        id,
        user_id,
        home,
        availability,
    )
    .await
}

async fn insert_spaces(
    transaction: &mut Transaction<'_, Postgres>,
    query: &str,
    parent_id: &str,
    user_id: &str,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    let spaces: Vec<&str> = availability
        .space_ids
        .iter()
        .map(String::as_str)
        .filter(|space_id| *space_id != home)
        .collect();
    if spaces.is_empty() {
        return Ok(());
    }
    sqlx::query(query)
        .bind(parent_id)
        .bind(user_id)
        .bind(spaces)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

/// Secrets of an item available beyond one space are the account's, so every such space reads
/// them; otherwise the secret belongs to the home space.
async fn settle_secret(
    transaction: &mut Transaction<'_, Postgres>,
    user_id: &str,
    secret_id: Option<&str>,
    home: &str,
    availability: &SpaceAvailability,
) -> Result<(), SetError> {
    let Some(secret_id) = secret_id else {
        return Ok(());
    };
    let space: Option<&str> = if availability.all_spaces || availability.space_ids.len() > 1 {
        None
    } else {
        Some(home)
    };
    sqlx::query(MOVE_SECRET)
        .bind(space)
        .bind(secret_id)
        .bind(user_id)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

fn dedupe(space_ids: &[String]) -> Vec<String> {
    let mut unique = Vec::with_capacity(space_ids.len());
    for space_id in space_ids {
        if !unique.contains(space_id) {
            unique.push(space_id.clone());
        }
    }
    unique
}

#[cfg(test)]
mod tests {
    use super::dedupe;

    #[test]
    fn requested_spaces_keep_their_first_order() {
        let spaces = vec![
            "b".to_string(),
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
            "a".to_string(),
        ];
        assert_eq!(dedupe(&spaces), ["b", "a", "c"]);
    }
}
