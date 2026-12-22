# UniFi DNS Sync & Watcher TTL Design

## Intent & Why

Extend the `unifi` provider to read and synchronize UniFi DNS records (`A_RECORD` / `AAAA_RECORD`) via the UniFi Network Integration API v1, using the selector format `{instanceName}:dns:{domainName}`. At the same time, add an optional per-watcher `ttl` configuration property (seconds, default `60` on create) shared across both UniFi DNS and Cloudflare targets.

## Goals, Non-Goals, Anti-Goals

- **Goals**:
  - Support `dns:{domainName}` on `UnifiProvider` for both `get` (read/source) and `set` (target upsert).
  - Resolve and cache UniFi `siteId` via `GET /proxy/network/integration/v1/sites`.
  - Support dual-stack (`A_RECORD` + `AAAA_RECORD`) on the same domain via existing same-family comparison in `DdnsEngine`.
  - Add optional `ttl: <u64>` to `WatcherConfig` and propagate it to `Provider::set` for both `unifi` DNS and `cloudflare`.
- **Non-Goals**:
  - Triggering DNS updates when only `ttl` changes while the IP is unchanged.
  - Managing disabled DNS policies or record types other than `A_RECORD` and `AAAA_RECORD`.
  - Adding a `site` config override for multi-site UniFi controllers (defaults to `internalReference == "default"`, falling back to the first site).
- **Anti-Goals**:
  - Breaking existing `unifi` (`wan1.*`, `wan2.*`, `vpnclient:*`) or `cloudflare` configurations.
  - Committing personal domains, hostnames, or API keys in code, tests, or docs (use `example.com`).

## Constraints

- Rust `1.99.1`, `edition = "2024"`, minimal dependencies (already has `reqwest`, `serde_json`, `tokio::sync::OnceCell`, `urlencoding`, `wiremock`).
- UniFi Integration API v1 uses the existing `X-API-KEY` header and `base_url` (with `insecure` TLS flag).

## Approaches Considered

### Wiring `ttl` into `Provider::set`

1. **Direct parameter (Chosen)**: `Provider::set(&self, name: &str, ip: IpAddr, ttl: Option<u64>) -> Result<()>`.
   - *Trade-off*: Minimal diff and zero boilerplate for an internal trait with 3 providers; adding future write options would update the signature again.
2. **Options struct**: `SetOptions { pub ttl: Option<u64> }` passed to `Provider::set`.
   - *Trade-off*: More extensible for future options, but unnecessary ceremony for a single field today.

### Integrating UniFi DNS

1. **Extend `UnifiProvider` directly (Chosen)**: Add `dns:{domainName}` alongside `wan*` and `vpnclient:*` using a lazy `OnceCell<String>` for `site_id` (mirroring `CloudflareProvider::zone_id`).
   - *Trade-off*: Reuses existing `host`, `apikey`, `insecure`, and `X-API-KEY` auth with no new provider type.
2. **Separate `unifi-dns` provider**: Would duplicate provider config and HTTP client setup for the same controller.

## Design Decisions

### Config & Engine (`src/config.rs`, `src/engine.rs`)

- Add `#[serde(default)] pub ttl: Option<u64>` to `WatcherConfig` and `pub ttl: Option<u64>` to `WatcherState`.
- `DdnsEngine::sync_target` passes `watcher.ttl` to `tgt_provider.set(tgt_param, current_ip, ttl)`.

### Provider Trait (`src/providers/mod.rs`)

- Update `Provider::set(&self, name: &str, ip: IpAddr, ttl: Option<u64>) -> Result<()>`.
- `LocalProvider` and `UnifiProvider` (`vpnclient:*`) ignore `ttl`.

### TTL Semantics (UniFi DNS & Cloudflare)

- **`ttl: Some(v)` configured on watcher**: Use `v` for both `POST` (create) and `PUT` (update).
- **`ttl: None` (omitted on watcher)**: Preserve the existing record's TTL on `PUT`; use default `60` on `POST` (or if existing record omits TTL).

### UniFi DNS (`src/providers/unifi.rs`)

- **Site ID**: Add `site_id: OnceCell<String>` (reset in `initialize`). Lazily call `GET {base_url}/proxy/network/integration/v1/sites` with `X-API-KEY`, choosing the entry where `internalReference == "default"` (or falling back to `data[0]`), erroring if `data` is empty.
- **Validation**: Accept `dns:{domainName}` (non-empty trimmed domain) in both `validate_source` and `validate_target`.
- **`get("dns:{domainName}")`**:
  - Build filter: `and(enabled.eq(true), domain.eq('{domainName}'))` (URL-encoded in `?filter=...`).
  - `GET {base_url}/proxy/network/integration/v1/sites/{siteId}/dns/policies?filter=...`.
  - Parse `ipv4Address` for `type == "A_RECORD"` and `ipv6Address` for `type == "AAAA_RECORD"`, returning `Vec<IpAddr>`.
- **`set("dns:{domainName}", ip, ttl)`**:
  - Map `IpAddr::V4` -> `("A_RECORD", "ipv4Address")`, `IpAddr::V6` -> `("AAAA_RECORD", "ipv6Address")`.
  - Lookup with filter: `and(enabled.eq(true), type.eq('{recordType}'), domain.eq('{domainName}'))`.
  - Determine `ttl_seconds`: `ttl.unwrap_or_else(|| existing_ttl.unwrap_or(60))`.
  - Build payload: `{ "type": record_type, "enabled": true, "domain": domain, ip_field: ip.to_string(), "ttlSeconds": ttl_seconds }`.
  - If an existing policy is found (`data[0].id`), `PUT .../sites/{siteId}/dns/policies/{id}`; otherwise `POST .../sites/{siteId}/dns/policies`.

## Left to the Builder

- Exact helper method structure inside `UnifiProvider` and error message phrasing.
- Unit tests (`wiremock` tests for site caching, DNS `get`/`set` create & update with explicit and default TTL, selector validation, Cloudflare explicit/default TTL, and `WatcherConfig` YAML parsing for `ttl`).
- Documentation updates in `README.md` and `AGENTS.md`.
