use crate::providers::Provider;
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;
use tokio::sync::OnceCell;
use tracing::debug;

#[derive(Debug, Deserialize)]
struct UnifiEnvelope<T> {
    data: Vec<T>,
}

pub struct UnifiProvider {
    client: Client,
    base_url: String,
    apikey: String,
    site_id: OnceCell<String>,
}

impl Default for UnifiProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl UnifiProvider {
    pub fn new() -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("failed to build reqwest client");
        Self {
            client,
            base_url: String::new(),
            apikey: String::new(),
            site_id: OnceCell::new(),
        }
    }

    async fn get_wan_ips(&self, wan_field: &str, want_ipv6: bool) -> Result<Vec<IpAddr>> {
        let url = format!("{}/proxy/network/api/s/default/stat/device", self.base_url);
        debug!("Querying UniFi device stats from {}", url);

        let resp = self
            .client
            .get(&url)
            .header("X-API-KEY", &self.apikey)
            .send()
            .await
            .context("failed to query UniFi stat/device endpoint")?;

        let status = resp.status();
        let text = resp
            .text()
            .await
            .context("failed to read UniFi stat/device response body")?;

        if !status.is_success() {
            bail!("UniFi API error in stat/device: HTTP {} - {}", status, text);
        }

        let env: UnifiEnvelope<Value> = serde_json::from_str(&text)
            .with_context(|| format!("failed to parse UniFi stat/device JSON: {}", text))?;

        let mut ips = Vec::new();
        for device in &env.data {
            let Some(wan_obj) = device.get(wan_field) else {
                continue;
            };

            if want_ipv6 {
                if let Some(ipv6_arr) = wan_obj.get("ipv6").and_then(|v| v.as_array()) {
                    for ip_val in ipv6_arr {
                        if let Some(ip_str) = ip_val.as_str() {
                            if let Some(v6) = parse_unifi_ipv6(ip_str) {
                                let ip = IpAddr::V6(v6);
                                if !ips.contains(&ip) {
                                    ips.push(ip);
                                }
                            }
                        }
                    }
                } else if let Some(ip_str) = wan_obj.get("ipv6").and_then(|v| v.as_str()) {
                    if let Some(v6) = parse_unifi_ipv6(ip_str) {
                        let ip = IpAddr::V6(v6);
                        if !ips.contains(&ip) {
                            ips.push(ip);
                        }
                    }
                }
            } else if let Some(ip_str) = wan_obj.get("ip").and_then(|v| v.as_str()) {
                let clean = ip_str.split('/').next().unwrap_or(ip_str).trim();
                if let Ok(v4) = clean.parse::<Ipv4Addr>() {
                    if !v4.is_unspecified() && !v4.is_loopback() {
                        let ip = IpAddr::V4(v4);
                        if !ips.contains(&ip) {
                            ips.push(ip);
                        }
                    }
                }
            }
        }

        Ok(ips)
    }

    async fn fetch_network_configs(&self) -> Result<Vec<Value>> {
        let url = format!(
            "{}/proxy/network/api/s/default/rest/networkconf/",
            self.base_url
        );
        debug!("Querying UniFi networkconf from {}", url);

        let resp = self
            .client
            .get(&url)
            .header("X-API-KEY", &self.apikey)
            .send()
            .await
            .context("failed to query UniFi rest/networkconf endpoint")?;

        let status = resp.status();
        let text = resp
            .text()
            .await
            .context("failed to read UniFi networkconf response")?;

        if !status.is_success() {
            bail!(
                "UniFi API error in rest/networkconf: HTTP {} - {}",
                status,
                text
            );
        }

        let env: UnifiEnvelope<Value> = serde_json::from_str(&text)
            .with_context(|| format!("failed to parse UniFi networkconf JSON: {}", text))?;

        Ok(env.data)
    }

    async fn get_vpn_client_ip(&self, vpn_name: &str) -> Result<Vec<IpAddr>> {
        let configs = self.fetch_network_configs().await?;
        let node = configs
            .into_iter()
            .find(|c| c.get("name").and_then(|v| v.as_str()) == Some(vpn_name))
            .ok_or_else(|| anyhow!("UniFi VPN client '{}' not found", vpn_name))?;

        if let Some(peer_ip_str) = node
            .get("wireguard_client_peer_ip")
            .and_then(|v| v.as_str())
        {
            if let Ok(ip) = peer_ip_str.trim().parse::<IpAddr>() {
                return Ok(vec![ip]);
            }
        }

        Ok(Vec::new())
    }

    async fn set_vpn_client_ip(&self, vpn_name: &str, ip: IpAddr) -> Result<()> {
        let configs = self.fetch_network_configs().await?;
        let mut node = configs
            .into_iter()
            .find(|c| c.get("name").and_then(|v| v.as_str()) == Some(vpn_name))
            .ok_or_else(|| anyhow!("UniFi VPN client '{}' not found", vpn_name))?;

        let id = node
            .get("_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("UniFi VPN client '{}' is missing '_id'", vpn_name))?
            .to_string();

        if let Some(obj) = node.as_object_mut() {
            obj.insert(
                "wireguard_client_peer_ip".to_string(),
                json!(ip.to_string()),
            );
        }

        let put_url = format!(
            "{}/proxy/network/api/s/default/rest/networkconf/{}",
            self.base_url, id
        );
        debug!(
            "Updating UniFi VPN client '{}' (id: {}) peer IP -> {}",
            vpn_name, id, ip
        );

        let resp = self
            .client
            .put(&put_url)
            .header("X-API-KEY", &self.apikey)
            .json(&node)
            .send()
            .await
            .with_context(|| format!("failed to update UniFi VPN client '{}'", vpn_name))?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            bail!(
                "updating UniFi VPN client '{}' failed: HTTP {} - {}",
                vpn_name,
                status,
                body
            );
        }

        Ok(())
    }

    async fn resolve_site_id(&self) -> Result<&str> {
        self.site_id
            .get_or_try_init(|| async {
                let url = format!("{}/proxy/network/integration/v1/sites", self.base_url);
                debug!("Resolving UniFi site ID from {}", url);

                let resp = self
                    .client
                    .get(&url)
                    .header("X-API-KEY", &self.apikey)
                    .send()
                    .await
                    .context("failed to query UniFi integration sites endpoint")?;

                let status = resp.status();
                let text = resp
                    .text()
                    .await
                    .context("failed to read UniFi integration sites response")?;

                if !status.is_success() {
                    bail!(
                        "UniFi API error in integration/v1/sites: HTTP {} - {}",
                        status,
                        text
                    );
                }

                let env: UnifiEnvelope<Value> = serde_json::from_str(&text)
                    .with_context(|| format!("failed to parse UniFi sites JSON: {}", text))?;

                let site = env
                    .data
                    .iter()
                    .find(|s| {
                        s.get("internalReference").and_then(|v| v.as_str()) == Some("default")
                    })
                    .or_else(|| env.data.first())
                    .ok_or_else(|| anyhow!("no UniFi sites returned by integration API"))?;

                let id = site
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow!("UniFi site entry is missing 'id'"))?;

                Ok(id.to_string())
            })
            .await
            .map(String::as_str)
    }

    async fn query_dns_policies(&self, site_id: &str, filter: &str) -> Result<Vec<Value>> {
        let url = format!(
            "{}/proxy/network/integration/v1/sites/{}/dns/policies?filter={}",
            self.base_url,
            site_id,
            urlencoding::encode(filter)
        );
        debug!("Querying UniFi DNS policies from {}", url);

        let resp = self
            .client
            .get(&url)
            .header("X-API-KEY", &self.apikey)
            .send()
            .await
            .context("failed to query UniFi DNS policies endpoint")?;

        let status = resp.status();
        let text = resp
            .text()
            .await
            .context("failed to read UniFi DNS policies response")?;

        if !status.is_success() {
            bail!(
                "UniFi API error in dns/policies: HTTP {} - {}",
                status,
                text
            );
        }

        let env: UnifiEnvelope<Value> = serde_json::from_str(&text)
            .with_context(|| format!("failed to parse UniFi DNS policies JSON: {}", text))?;

        Ok(env.data)
    }

    async fn get_dns_ips(&self, domain: &str) -> Result<Vec<IpAddr>> {
        let site_id = self.resolve_site_id().await?;
        let filter = format!("and(enabled.eq(true), domain.eq('{}'))", domain);
        let policies = self.query_dns_policies(site_id, &filter).await?;

        let mut ips = Vec::new();
        for policy in &policies {
            let rec_type = policy.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let raw_ip = match rec_type {
                "A_RECORD" => policy.get("ipv4Address").and_then(|v| v.as_str()),
                "AAAA_RECORD" => policy.get("ipv6Address").and_then(|v| v.as_str()),
                _ => None,
            };
            if let Some(ip_str) = raw_ip {
                if let Ok(ip) = ip_str.trim().parse::<IpAddr>() {
                    if !ips.contains(&ip) {
                        ips.push(ip);
                    }
                }
            }
        }

        Ok(ips)
    }

    async fn set_dns_ip(&self, domain: &str, ip: IpAddr, ttl: Option<u64>) -> Result<()> {
        let site_id = self.resolve_site_id().await?;
        let (record_type, ip_field) = match ip {
            IpAddr::V4(_) => ("A_RECORD", "ipv4Address"),
            IpAddr::V6(_) => ("AAAA_RECORD", "ipv6Address"),
        };

        let filter = format!(
            "and(enabled.eq(true), type.eq('{}'), domain.eq('{}'))",
            record_type, domain
        );
        let policies = self.query_dns_policies(site_id, &filter).await?;
        let existing = policies.first();

        let ttl_seconds = ttl.unwrap_or_else(|| {
            existing
                .and_then(|p| p.get("ttlSeconds"))
                .and_then(|t| t.as_u64())
                .unwrap_or(60)
        });

        let payload = json!({
            "type": record_type,
            "enabled": true,
            "domain": domain,
            ip_field: ip.to_string(),
            "ttlSeconds": ttl_seconds,
        });

        let resp = if let Some(policy_id) = existing
            .and_then(|p| p.get("id"))
            .and_then(|v| v.as_str())
        {
            let put_url = format!(
                "{}/proxy/network/integration/v1/sites/{}/dns/policies/{}",
                self.base_url, site_id, policy_id
            );
            debug!(
                "Updating UniFi DNS {} record '{}' (id: {}) -> {} (ttl: {})",
                record_type, domain, policy_id, ip, ttl_seconds
            );
            self.client
                .put(&put_url)
                .header("X-API-KEY", &self.apikey)
                .json(&payload)
                .send()
                .await
                .with_context(|| {
                    format!("failed to update UniFi DNS {} record '{}'", record_type, domain)
                })?
        } else {
            let post_url = format!(
                "{}/proxy/network/integration/v1/sites/{}/dns/policies",
                self.base_url, site_id
            );
            debug!(
                "Creating UniFi DNS {} record '{}' -> {} (ttl: {})",
                record_type, domain, ip, ttl_seconds
            );
            self.client
                .post(&post_url)
                .header("X-API-KEY", &self.apikey)
                .json(&payload)
                .send()
                .await
                .with_context(|| {
                    format!("failed to create UniFi DNS {} record '{}'", record_type, domain)
                })?
        };

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            bail!(
                "UniFi DNS upsert failed for '{}' ({}): HTTP {} - {}",
                domain,
                record_type,
                status,
                body
            );
        }

        Ok(())
    }
}

fn parse_unifi_ipv6(raw: &str) -> Option<Ipv6Addr> {
    let clean = raw.split('/').next().unwrap_or(raw).trim();
    let v6 = clean.parse::<Ipv6Addr>().ok()?;
    if v6.is_loopback() || v6.is_unspecified() || v6.is_unicast_link_local() {
        return None;
    }
    Some(v6)
}

#[async_trait]
impl Provider for UnifiProvider {
    async fn initialize(&mut self, config: &HashMap<String, String>) -> Result<()> {
        let host = config
            .get("host")
            .ok_or_else(|| anyhow!("unifi provider requires 'host' in config"))?
            .trim();
        let apikey = config
            .get("apikey")
            .ok_or_else(|| anyhow!("unifi provider requires 'apikey' in config"))?
            .trim()
            .to_string();

        if host.is_empty() {
            bail!("unifi 'host' cannot be empty");
        }
        if apikey.is_empty() {
            bail!("unifi 'apikey' cannot be empty");
        }

        let insecure = config
            .get("insecure")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
            .unwrap_or(false);

        self.client = Client::builder()
            .timeout(Duration::from_secs(15))
            .danger_accept_invalid_certs(insecure)
            .build()
            .context("failed to build reqwest client for unifi provider")?;

        if let Some(base_url) = config.get("base_url") {
            self.base_url = base_url.trim_end_matches('/').to_string();
        } else {
            let clean_host = host
                .strip_prefix("https://")
                .or_else(|| host.strip_prefix("http://"))
                .unwrap_or(host)
                .trim_end_matches('/');
            self.base_url = format!("https://{}", clean_host);
        }

        self.apikey = apikey;
        self.site_id = OnceCell::new();
        Ok(())
    }

    fn validate_source(&self, name: &str) -> Result<()> {
        let name = name.trim();
        match name {
            "wan1.ipv4" | "wan1.ipv6" | "wan2.ipv4" | "wan2.ipv6" => Ok(()),
            _ if name.starts_with("vpnclient:") => {
                let vpn_name = name["vpnclient:".len()..].trim();
                if vpn_name.is_empty() {
                    bail!("unifi vpnclient selector requires a name (vpnclient:$NAME)");
                }
                Ok(())
            }
            _ if name.starts_with("dns:") => {
                let domain = name["dns:".len()..].trim();
                if domain.is_empty() {
                    bail!("unifi dns selector requires a domain (dns:$DOMAIN)");
                }
                Ok(())
            }
            other => bail!(
                "unsupported unifi get selector '{}': expected wan1.ipv4, wan1.ipv6, wan2.ipv4, wan2.ipv6, vpnclient:$NAME, or dns:$DOMAIN",
                other
            ),
        }
    }

    fn validate_target(&self, name: &str) -> Result<()> {
        let name = name.trim();
        if let Some(vpn_name) = name.strip_prefix("vpnclient:") {
            if vpn_name.trim().is_empty() {
                bail!("unifi vpnclient selector requires a name (vpnclient:$NAME)");
            }
            Ok(())
        } else if let Some(domain) = name.strip_prefix("dns:") {
            if domain.trim().is_empty() {
                bail!("unifi dns selector requires a domain (dns:$DOMAIN)");
            }
            Ok(())
        } else {
            bail!(
                "unsupported unifi set selector '{}': only 'vpnclient:$NAME' or 'dns:$DOMAIN' can be updated",
                name
            )
        }
    }

    async fn get(&self, name: &str) -> Result<Vec<IpAddr>> {
        let name = name.trim();
        match name {
            "wan1.ipv4" => self.get_wan_ips("wan1", false).await,
            "wan1.ipv6" => self.get_wan_ips("wan1", true).await,
            "wan2.ipv4" => self.get_wan_ips("wan2", false).await,
            "wan2.ipv6" => self.get_wan_ips("wan2", true).await,
            _ if name.starts_with("vpnclient:") => {
                let vpn_name = name["vpnclient:".len()..].trim();
                if vpn_name.is_empty() {
                    bail!("unifi vpnclient selector requires a name (vpnclient:$NAME)");
                }
                self.get_vpn_client_ip(vpn_name).await
            }
            _ if name.starts_with("dns:") => {
                let domain = name["dns:".len()..].trim();
                if domain.is_empty() {
                    bail!("unifi dns selector requires a domain (dns:$DOMAIN)");
                }
                self.get_dns_ips(domain).await
            }
            other => bail!(
                "unsupported unifi get selector '{}': expected wan1.ipv4, wan1.ipv6, wan2.ipv4, wan2.ipv6, vpnclient:$NAME, or dns:$DOMAIN",
                other
            ),
        }
    }

    async fn set(&self, name: &str, ip: IpAddr, ttl: Option<u64>) -> Result<()> {
        let name = name.trim();
        if let Some(vpn_name) = name.strip_prefix("vpnclient:") {
            let vpn_name = vpn_name.trim();
            if vpn_name.is_empty() {
                bail!("unifi vpnclient selector requires a name (vpnclient:$NAME)");
            }
            self.set_vpn_client_ip(vpn_name, ip).await
        } else if let Some(domain) = name.strip_prefix("dns:") {
            let domain = domain.trim();
            if domain.is_empty() {
                bail!("unifi dns selector requires a domain (dns:$DOMAIN)");
            }
            self.set_dns_ip(domain, ip, ttl).await
        } else {
            bail!(
                "unsupported unifi set selector '{}': only 'vpnclient:$NAME' or 'dns:$DOMAIN' can be updated",
                name
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn test_unifi_wan1_wan2_ipv4_and_ipv6() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/proxy/network/api/s/default/stat/device"))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "meta": { "rc": "ok" },
                "data": [
                    {
                        "name": "USW-Switch",
                        "type": "usw"
                    },
                    {
                        "name": "UDM-Pro",
                        "type": "udm",
                        "wan1": {
                            "ip": "203.0.113.10",
                            "ipv6": [
                                "fe80::1234:56ff:fe78:9abc/64",
                                "2600:1700:1111:2222::1/64"
                            ]
                        },
                        "wan2": {
                            "ip": "198.51.100.42",
                            "ipv6": [
                                "2001:db8:9999::2/64"
                            ]
                        }
                    }
                ]
            })))
            .mount(&server)
            .await;

        let mut provider = UnifiProvider::new();
        let mut cfg = HashMap::new();
        cfg.insert("host".to_string(), "unifi.site-a.example.com".to_string());
        cfg.insert("apikey".to_string(), "unifi-key".to_string());
        cfg.insert("base_url".to_string(), server.uri());
        provider.initialize(&cfg).await.unwrap();

        assert_eq!(
            provider.get("wan1.ipv4").await.unwrap(),
            vec!["203.0.113.10".parse::<IpAddr>().unwrap()]
        );
        assert_eq!(
            provider.get("wan1.ipv6").await.unwrap(),
            vec!["2600:1700:1111:2222::1".parse::<IpAddr>().unwrap()]
        );
        assert_eq!(
            provider.get("wan2.ipv4").await.unwrap(),
            vec!["198.51.100.42".parse::<IpAddr>().unwrap()]
        );
        assert_eq!(
            provider.get("wan2.ipv6").await.unwrap(),
            vec!["2001:db8:9999::2".parse::<IpAddr>().unwrap()]
        );
    }

    #[tokio::test]
    async fn test_unifi_vpnclient_get_and_set() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/proxy/network/api/s/default/rest/networkconf/"))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "meta": { "rc": "ok" },
                "data": [
                    {
                        "_id": "net-default",
                        "name": "Default",
                        "purpose": "corporate"
                    },
                    {
                        "_id": "vpn-br-id",
                        "name": "Unifi-BR",
                        "wireguard_client_peer_ip": "2001:db8::1"
                    }
                ]
            })))
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path(
                "/proxy/network/api/s/default/rest/networkconf/vpn-br-id",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "meta": { "rc": "ok" },
                "data": []
            })))
            .expect(1)
            .mount(&server)
            .await;

        let mut provider = UnifiProvider::new();
        let mut cfg = HashMap::new();
        cfg.insert("host".to_string(), "unifi.site-a.example.com".to_string());
        cfg.insert("apikey".to_string(), "unifi-key".to_string());
        cfg.insert("base_url".to_string(), server.uri());
        provider.initialize(&cfg).await.unwrap();

        let current = provider.get("vpnclient:Unifi-BR").await.unwrap();
        assert_eq!(current, vec!["2001:db8::1".parse::<IpAddr>().unwrap()]);

        provider
            .set("vpnclient:Unifi-BR", "2001:db8::1234".parse().unwrap(), None)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn test_unifi_dns_validation() {
        let provider = UnifiProvider::new();

        assert!(provider.validate_source("dns:nas.example.com").is_ok());
        assert!(provider.validate_target("dns:nas.example.com").is_ok());

        assert!(provider.validate_source("dns:").is_err());
        assert!(provider.validate_source("dns:   ").is_err());
        assert!(provider.validate_target("dns:").is_err());
        assert!(provider.validate_target("dns:   ").is_err());

        assert!(provider.get("dns:").await.is_err());
        assert!(
            provider
                .set("dns:", "192.168.1.10".parse().unwrap(), None)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn test_unifi_site_id_selection_and_empty_error() {
        // 1. Multiple sites: picks internalReference == "default" even if not first, and caches siteId
        let server_multi = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/proxy/network/integration/v1/sites"))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "offset": 0,
                "limit": 25,
                "count": 2,
                "totalCount": 2,
                "data": [
                    { "id": "site-other-id", "internalReference": "other", "name": "Other" },
                    { "id": "site-default-id", "internalReference": "default", "name": "Default" }
                ]
            })))
            .expect(1)
            .mount(&server_multi)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-default-id/dns/policies",
            ))
            .and(query_param(
                "filter",
                "and(enabled.eq(true), domain.eq('a.example.com'))",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": []
            })))
            .expect(2)
            .mount(&server_multi)
            .await;

        let mut prov_multi = UnifiProvider::new();
        let mut cfg = HashMap::new();
        cfg.insert("host".to_string(), "unifi.site-a.example.com".to_string());
        cfg.insert("apikey".to_string(), "unifi-key".to_string());
        cfg.insert("base_url".to_string(), server_multi.uri());
        prov_multi.initialize(&cfg).await.unwrap();

        assert!(prov_multi.get("dns:a.example.com").await.unwrap().is_empty());
        assert!(prov_multi.get("dns:a.example.com").await.unwrap().is_empty());

        // 2. Fallback to data[0] when no "default" internalReference exists
        let server_fallback = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/proxy/network/integration/v1/sites"))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    { "id": "site-branch-id", "internalReference": "branch", "name": "Branch" }
                ]
            })))
            .expect(1)
            .mount(&server_fallback)
            .await;

        Mock::given(method("GET"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-branch-id/dns/policies",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": []
            })))
            .expect(1)
            .mount(&server_fallback)
            .await;

        let mut prov_fallback = UnifiProvider::new();
        cfg.insert("base_url".to_string(), server_fallback.uri());
        prov_fallback.initialize(&cfg).await.unwrap();
        assert!(
            prov_fallback
                .get("dns:a.example.com")
                .await
                .unwrap()
                .is_empty()
        );

        // 3. Empty sites list returns an error
        let server_empty = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/proxy/network/integration/v1/sites"))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": []
            })))
            .mount(&server_empty)
            .await;

        let mut prov_empty = UnifiProvider::new();
        cfg.insert("base_url".to_string(), server_empty.uri());
        prov_empty.initialize(&cfg).await.unwrap();
        assert!(prov_empty.get("dns:a.example.com").await.is_err());
    }

    #[tokio::test]
    async fn test_unifi_dns_get_and_set_create_and_update() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/proxy/network/integration/v1/sites"))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "offset": 0,
                "limit": 25,
                "count": 1,
                "totalCount": 1,
                "data": [
                    {
                        "id": "site-123",
                        "internalReference": "default",
                        "name": "Default"
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        // GET all records for nas.example.com (includes CNAME_RECORD and bad IP which should be ignored)
        Mock::given(method("GET"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-123/dns/policies",
            ))
            .and(query_param(
                "filter",
                "and(enabled.eq(true), domain.eq('nas.example.com'))",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "type": "A_RECORD",
                        "id": "pol-a",
                        "enabled": true,
                        "domain": "nas.example.com",
                        "ipv4Address": "192.168.1.10",
                        "ttlSeconds": 14400
                    },
                    {
                        "type": "AAAA_RECORD",
                        "id": "pol-aaaa",
                        "enabled": true,
                        "domain": "nas.example.com",
                        "ipv6Address": "2001:db8::6",
                        "ttlSeconds": 0
                    },
                    {
                        "type": "CNAME_RECORD",
                        "id": "pol-cname",
                        "enabled": true,
                        "domain": "nas.example.com",
                        "target": "other.example.com"
                    },
                    {
                        "type": "A_RECORD",
                        "id": "pol-bad-a",
                        "enabled": true,
                        "domain": "nas.example.com",
                        "ipv4Address": "not-an-ip",
                        "ttlSeconds": 60
                    },
                    {
                        "type": "AAAA_RECORD",
                        "id": "pol-empty-aaaa",
                        "enabled": true,
                        "domain": "nas.example.com",
                        "ipv6Address": "",
                        "ttlSeconds": 60
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        // Update existing A_RECORD with ttl=None -> preserves ttlSeconds: 14400
        Mock::given(method("GET"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-123/dns/policies",
            ))
            .and(query_param(
                "filter",
                "and(enabled.eq(true), type.eq('A_RECORD'), domain.eq('nas.example.com'))",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "type": "A_RECORD",
                        "id": "pol-a",
                        "enabled": true,
                        "domain": "nas.example.com",
                        "ipv4Address": "192.168.1.10",
                        "ttlSeconds": 14400
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-123/dns/policies/pol-a",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .and(body_json(json!({
                "type": "A_RECORD",
                "enabled": true,
                "domain": "nas.example.com",
                "ipv4Address": "192.168.1.20",
                "ttlSeconds": 14400
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "type": "A_RECORD",
                "id": "pol-a",
                "enabled": true,
                "domain": "nas.example.com",
                "ipv4Address": "192.168.1.20",
                "ttlSeconds": 14400
            })))
            .expect(1)
            .mount(&server)
            .await;

        // Update existing AAAA_RECORD with explicit ttl=Some(300) -> overrides ttlSeconds: 0
        Mock::given(method("GET"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-123/dns/policies",
            ))
            .and(query_param(
                "filter",
                "and(enabled.eq(true), type.eq('AAAA_RECORD'), domain.eq('nas.example.com'))",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "type": "AAAA_RECORD",
                        "id": "pol-aaaa",
                        "enabled": true,
                        "domain": "nas.example.com",
                        "ipv6Address": "2001:db8::6",
                        "ttlSeconds": 0
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-123/dns/policies/pol-aaaa",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .and(body_json(json!({
                "type": "AAAA_RECORD",
                "enabled": true,
                "domain": "nas.example.com",
                "ipv6Address": "2001:db8::7",
                "ttlSeconds": 300
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "type": "AAAA_RECORD",
                "id": "pol-aaaa",
                "enabled": true,
                "domain": "nas.example.com",
                "ipv6Address": "2001:db8::7",
                "ttlSeconds": 300
            })))
            .expect(1)
            .mount(&server)
            .await;

        // Create new A_RECORD with ttl=None -> defaults to ttlSeconds: 60
        Mock::given(method("GET"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-123/dns/policies",
            ))
            .and(query_param(
                "filter",
                "and(enabled.eq(true), type.eq('A_RECORD'), domain.eq('new.example.com'))",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": []
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-123/dns/policies",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .and(body_json(json!({
                "type": "A_RECORD",
                "enabled": true,
                "domain": "new.example.com",
                "ipv4Address": "192.168.1.50",
                "ttlSeconds": 60
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "type": "A_RECORD",
                "id": "pol-new-a",
                "enabled": true,
                "domain": "new.example.com",
                "ipv4Address": "192.168.1.50",
                "ttlSeconds": 60
            })))
            .expect(1)
            .mount(&server)
            .await;

        // Create new AAAA_RECORD with explicit ttl=Some(120)
        Mock::given(method("GET"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-123/dns/policies",
            ))
            .and(query_param(
                "filter",
                "and(enabled.eq(true), type.eq('AAAA_RECORD'), domain.eq('new6.example.com'))",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": []
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path(
                "/proxy/network/integration/v1/sites/site-123/dns/policies",
            ))
            .and(header("X-API-KEY", "unifi-key"))
            .and(body_json(json!({
                "type": "AAAA_RECORD",
                "enabled": true,
                "domain": "new6.example.com",
                "ipv6Address": "2001:db8::50",
                "ttlSeconds": 120
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "type": "AAAA_RECORD",
                "id": "pol-new-aaaa",
                "enabled": true,
                "domain": "new6.example.com",
                "ipv6Address": "2001:db8::50",
                "ttlSeconds": 120
            })))
            .expect(1)
            .mount(&server)
            .await;

        let mut provider = UnifiProvider::new();
        let mut cfg = HashMap::new();
        cfg.insert("host".to_string(), "unifi.site-a.example.com".to_string());
        cfg.insert("apikey".to_string(), "unifi-key".to_string());
        cfg.insert("base_url".to_string(), server.uri());
        provider.initialize(&cfg).await.unwrap();

        let ips = provider.get("dns:nas.example.com").await.unwrap();
        assert_eq!(
            ips,
            vec![
                "192.168.1.10".parse::<IpAddr>().unwrap(),
                "2001:db8::6".parse::<IpAddr>().unwrap(),
            ]
        );

        provider
            .set(
                "dns:nas.example.com",
                "192.168.1.20".parse().unwrap(),
                None,
            )
            .await
            .unwrap();

        provider
            .set(
                "dns:nas.example.com",
                "2001:db8::7".parse().unwrap(),
                Some(300),
            )
            .await
            .unwrap();

        provider
            .set(
                "dns:new.example.com",
                "192.168.1.50".parse().unwrap(),
                None,
            )
            .await
            .unwrap();

        provider
            .set(
                "dns:new6.example.com",
                "2001:db8::50".parse().unwrap(),
                Some(120),
            )
            .await
            .unwrap();
    }
}
