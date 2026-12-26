//! One stable Pod name and one persistent volume claim per enrolled seat.
//! Only the worker decides when a live Pod can retire.
use super::{Runtime, State};
use crate::{http::validate_endpoint, identity::field};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf, time::Duration};
use ureq::tls::{PemItem, RootCerts, TlsConfig, parse_pem};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    api: String,
    namespace: String,
    image: String,
    token_file: Option<PathBuf>,
    ca_file: Option<PathBuf>,
    #[serde(default)]
    resources: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    node_selector: BTreeMap<String, String>,
}

pub(super) struct Cluster {
    cfg: Settings,
    http: ureq::Agent,
    pods: String,
    relay: String,
}

fn label(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

impl Cluster {
    pub fn new(
        cfg: Settings,
        relay: &str,
        nodes: impl Iterator<Item = impl AsRef<str>>,
    ) -> Result<Self> {
        validate_endpoint(&cfg.api)?;
        ensure!(
            label(&cfg.namespace) && nodes.into_iter().all(|n| label(n.as_ref())),
            "Kubernetes requires lower-case DNS labels"
        );
        ensure!(
            !cfg.image.trim().is_empty()
                && cfg
                    .resources
                    .keys()
                    .all(|k| matches!(k.as_str(), "requests" | "limits")),
            "invalid container settings"
        );
        ensure!(
            cfg.api.starts_with("https://") || (cfg.ca_file.is_none() && cfg.token_file.is_none()),
            "use HTTPS for Kubernetes credentials"
        );
        let mut http = ureq::Agent::config_builder()
            .max_redirects(0)
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .http_status_as_error(false);
        if let Some(path) = &cfg.ca_file {
            let pem = fs::read(path)?;
            let mut certs = Vec::new();
            for item in parse_pem(&pem) {
                if let PemItem::Certificate(cert) = item? {
                    certs.push(cert);
                }
            }
            ensure!(!certs.is_empty(), "no Kubernetes CA certificate");
            let tls = TlsConfig::builder()
                .root_certs(RootCerts::from(certs))
                .build();
            http = http.tls_config(tls);
        }
        let pods = format!(
            "{}/api/v1/namespaces/{}/pods",
            cfg.api.trim_end_matches('/'),
            cfg.namespace
        );
        let cluster = Self {
            cfg,
            http: http.build().into(),
            pods,
            relay: relay.to_owned(),
        };
        cluster.auth()?;
        Ok(cluster)
    }

    // Reopen a projected token on every request to pick up rotation.
    fn auth(&self) -> Result<ureq::http::HeaderMap> {
        let mut h = ureq::http::HeaderMap::new();
        if let Some(file) = &self.cfg.token_file {
            let token = fs::read_to_string(file)?;
            ensure!(!token.trim().is_empty(), "empty Kubernetes token");
            let mut value: ureq::http::HeaderValue = format!("Bearer {}", token.trim()).parse()?;
            value.set_sensitive(true);
            h.insert("Authorization", value);
        }
        Ok(h)
    }

    fn pod(&self, node: &str, idle: Option<u64>) -> Value {
        let name = format!("maacloud-{node}");
        let mut args = vec![
            "agent".to_string(),
            self.relay.clone(),
            format!("/state/{node}.secret.json"),
        ];
        if let Some(n) = idle {
            args.extend(["--idle-seconds".into(), n.to_string()])
        }
        json!({"apiVersion":"v1","kind":"Pod",
            "metadata":{"name":name,"namespace":self.cfg.namespace,
                "labels":{"app.kubernetes.io/managed-by":"maacloud","maacloud.dev/node":node}},
            "spec":{
                "restartPolicy":"Never","automountServiceAccountToken":false,
                "nodeSelector":self.cfg.node_selector,
                "securityContext":{"runAsNonRoot":true,"seccompProfile":{"type":"RuntimeDefault"}},
                "containers":[{
                    "name":"worker","image":self.cfg.image,"args":args,
                    "resources":self.cfg.resources,
                    "securityContext":{"allowPrivilegeEscalation":false,"capabilities":{"drop":["ALL"]}},
                    "volumeMounts":[{"name":"state","mountPath":"/state"}]
                }],
                "volumes":[{"name":"state","persistentVolumeClaim":{"claimName":name}}]
            }
        })
    }
}

impl Runtime for Cluster {
    fn state(&mut self, node: &str) -> Result<State> {
        let url = format!("{}/maacloud-{node}", self.pods);
        let mut req = self.http.get(&url);
        req.headers_mut().unwrap().extend(self.auth()?);
        let mut response = req.call()?;
        if response.status() == 404 {
            return Ok(State::Stopped);
        }
        ensure!(response.status() == 200, "failed to query pod");
        let data: Value = serde_json::from_slice(
            &response
                .body_mut()
                .with_config()
                .limit(1 << 20)
                .read_to_vec()?,
        )?;
        let meta = &data["metadata"];
        ensure!(
            meta["name"] == format!("maacloud-{node}")
                && meta["namespace"] == self.cfg.namespace
                && meta["labels"]["app.kubernetes.io/managed-by"] == "maacloud"
                && meta["labels"]["maacloud.dev/node"] == node
                && meta
                    .get("ownerReferences")
                    .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
                && data["spec"]["restartPolicy"] == "Never",
            "pod ownership mismatch"
        );
        let phase = &data["status"]["phase"];
        if !meta["deletionTimestamp"].is_null() || (phase != "Succeeded" && phase != "Failed") {
            return Ok(State::Running);
        }
        // Never delete a live replacement, even if the name was reused.
        let options = json!({"apiVersion":"v1","kind":"DeleteOptions","preconditions":{
            "uid":field(meta,"uid")?,"resourceVersion":field(meta,"resourceVersion")?
        }});
        let mut req = self
            .http
            .delete(url)
            .force_send_body()
            .header("Content-Type", "application/json");
        req.headers_mut().unwrap().extend(self.auth()?);
        let result = req.send(serde_json::to_vec(&options)?)?;
        ensure!(
            matches!(result.status().as_u16(), 200 | 202 | 404),
            "pod cleanup pending"
        );
        // Keep the slot reserved until a subsequent GET verifies removal.
        Ok(if phase == "Failed" {
            State::Failed
        } else {
            State::Running
        })
    }

    fn start(&mut self, node: &str, idle: Option<u64>) -> Result<()> {
        let mut req = self
            .http
            .post(&self.pods)
            .header("Content-Type", "application/json");
        req.headers_mut().unwrap().extend(self.auth()?);
        let response = req.send(serde_json::to_vec(&self.pod(node, idle))?)?;
        ensure!(response.status() == 201, "worker pod creation failed");
        Ok(())
    }
}
