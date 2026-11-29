use super::*;

const NOW: u64 = 1_800_000_000_000;
fn hash(n: u8) -> String {
    format!("0x{}", format!("{n:02x}").repeat(32))
}
fn addr(n: u8) -> String {
    format!("0x{}", format!("{n:02x}").repeat(20))
}
fn config() -> Config {
    serde_json::from_value(json!({
        "trust":{"revision":"test-1","chainId":"eip155:91342","easAddress":addr(1),
            "schemaRegistryAddress":addr(2),"schemaUid":hash(1),"attester":addr(3),
            "policyVersion":"v1","policyHash":hash(2),"configHash":hash(3),"engineVersion":"v1",
            "finality":"finalized","registrationBlock":"1"},
        "limits":{"timeoutMs":1000,"maxCalls":8,"maxResultBytes":100000,"maxObservationAgeMs":120000,
            "maxStateAgeMs":60000,"maxVerificationAgeMs":10000,"allowedClockSkewMs":0},
        "mode":"advisory","scopes":[{"chainId":"eip155:91342","token":addr(4),"pool":addr(5),
            "factory":addr(6),"quoteToken":addr(7),"venue":"uniswap_v2","scopeHash":hash(4)}]
    })).unwrap()
}
fn plan() -> Plan {
    let config = config();
    let target = Target {
        id: "p-k0".into(),
        scope: config.scopes[0].clone(),
        paths: vec!["/".into()],
    };
    Plan {
        config,
        targets: vec![target],
        unsupported: false,
        limit: false,
        calls: vec![],
    }
}
fn fact(p: &Plan) -> Value {
    let data = json!({
        "formatVersion":1,"subjectChainId":"91342","token":addr(4),"scopeHash":hash(4),
        "windowStart":NOW/1000-3610,"windowEnd":NOW/1000-10,"evaluationStepSec":60,
        "observedBlockNumber":"99","observedBlockHash":hash(9),"observationFinality":"finalized",
        "policyVersion":"v1","policyHash":hash(2),"configHash":hash(3),"engineVersion":"v1",
        "expectedCount":60,"passCount":50,"warnCount":8,"denyCount":0,"unknownCount":2,
        "currentRisk":"warn","currentRiskAt":NOW/1000-10,"evidenceHash":hash(6),
        "evidenceURI":"https://example.invalid/evidence/6","sequence":"2"
    });
    let attestation = json!({"uid":hash(7),"schemaUid":hash(1),"attester":addr(3),"recipient":addr(4),
        "timeSec":NOW/1000-1,"expirationTimeSec":NOW/1000+30,"revocationTimeSec":0,
        "revocable":true,"refUid":hash(8),"data":data});
    json!({"verification":"verified","subject":p.targets[0].scope,"trustRevision":"test-1",
        "verifiedAt":NOW,"anchor":{"number":"100","hash":hash(5),"timestampMs":NOW-1000,"finality":"finalized"},
        "evidenceHash":hash(6),"latestSequence":"2","attestation":attestation})
}
fn batch(f: Value) -> String {
    json!({"planId":"p","results":{"p-k0":f}}).to_string()
}

#[test]
fn verifies_counts_subject_and_native_deadline() {
    let p = plan();
    p.config.validate().unwrap();
    let report = p.evaluate("p", Some(&batch(fact(&p))), NOW, NOW + 20000);
    assert_eq!(report["status"], "verified");
    assert_eq!(report["targets"][0]["validUntil"], NOW + 10000);
    assert_eq!(report["targets"][0]["basis"], "default");
}

#[test]
fn rejects_certificate_binding_and_security_mutations() {
    let p = plan();
    let cases = [
        ("/subject/token", json!(addr(8)), "subject_mismatch"),
        ("/trustRevision", json!("another"), "trust_mismatch"),
        ("/attestation/recipient", json!(addr(8)), "scope_mismatch"),
        ("/attestation/attester", json!(addr(8)), "issuer_mismatch"),
        ("/attestation/schemaUid", json!(hash(8)), "schema_mismatch"),
        (
            "/attestation/data/configHash",
            json!(hash(8)),
            "trust_mismatch",
        ),
        (
            "/attestation/data/subjectChainId",
            json!("1"),
            "scope_mismatch",
        ),
        ("/attestation/data/passCount", json!(51), "invalid_input"),
        (
            "/attestation/data/expectedCount",
            json!(61),
            "invalid_input",
        ),
        (
            "/attestation/data/currentRisk",
            json!("deny"),
            "invalid_input",
        ),
        ("/attestation/expirationTimeSec", json!(0), "expired"),
        (
            "/attestation/revocationTimeSec",
            json!(NOW / 1000),
            "revoked",
        ),
        ("/verifiedAt", json!(NOW + 1), "invalid_input"),
        ("/anchor/finality", json!("safe"), "trust_mismatch"),
        ("/anchor/number", json!("98"), "reorg"),
        ("/evidenceHash", json!(hash(8)), "evidence_mismatch"),
        ("/latestSequence", json!("3"), "latest_unconfirmed"),
    ];
    for (path, value, reason) in cases {
        let mut f = fact(&p);
        *f.pointer_mut(path).unwrap() = value;
        let r = p.evaluate("p", Some(&batch(f)), NOW, NOW + 20000);
        assert_eq!(r["targets"][0]["reason"], reason, "{path}: {r}");
        assert!(r["targets"][0].get("risk").is_none(), "{path}");
    }
}

#[test]
fn expired_prefetch_and_repeated_anchor_cannot_extend_native_lease() {
    let p = plan();
    let f = fact(&p);
    let expired = p.evaluate("p", Some(&batch(f.clone())), NOW + 10000, NOW + 20000);
    assert_eq!(expired["targets"][0]["reason"], "stale");
    let mut f = f;
    f["verifiedAt"] = json!(NOW + 60000);
    f["attestation"]["expirationTimeSec"] = json!(NOW / 1000 + 120);
    let expired = p.evaluate("p", Some(&batch(f)), NOW + 60000, NOW + 120000);
    assert_eq!(expired["targets"][0]["reason"], "stale");
}

#[test]
fn rejects_foreign_and_unknown_calls_without_touching_policy_decision() {
    let p = plan();
    let foreign = json!({"planId":"foreign","results":{"p-k0":fact(&p)}}).to_string();
    assert_eq!(
        p.evaluate("p", Some(&foreign), NOW, NOW + 20000)["reason"],
        "plan_mismatch"
    );
    let extra = json!({"planId":"p","results":{"forged":fact(&p)}}).to_string();
    assert_eq!(
        p.evaluate("p", Some(&extra), NOW, NOW + 20000)["reason"],
        "invalid_input"
    );
    let missing = p.evaluate("p", None, NOW, NOW + 20000);
    let verdict = compose(
        json!({"decision":"allow","source":"evaluated","reasons":[]}),
        Some(missing),
    );
    assert_eq!(verdict["decision"], "allow");
    let valid = p.evaluate("p", Some(&batch(fact(&p))), NOW, NOW + 20000);
    for decision in ["allow", "warn", "deny"] {
        let v = compose(
            json!({"decision":decision,"source":"evaluated","reasons":[]}),
            Some(valid.clone()),
        );
        assert_eq!(
            v["decision"],
            if decision == "deny" { "deny" } else { "warn" }
        );
        assert_eq!(v["source"], "evaluated");
    }
}

fn node(body: Value, path: Vec<usize>) -> Node {
    Node {
        path,
        action: serde_json::from_value(body).unwrap(),
        meta: serde_json::from_value(json!({"submitted_at":NOW,"submitter":addr(8),
            "nature":{"kind":"offchain_sig","domain":{"name":"test"},"deadline":NOW}}))
        .unwrap(),
        tx: crate::runtime::dto::TxInput::new("eip155:91342".into(), addr(8), addr(4)),
        calls: vec![],
        planning_error: None,
        matched: false,
    }
}
fn transfer() -> Value {
    json!({"domain":"token","action":"erc20_transfer",
        "token":{"key":{"standard":"erc20","chain":"eip155:91342","address":addr(4)}},
        "recipient":addr(8),"amount":"0x1"
    })
}
#[test]
fn transfer_plans_local_scope_and_deduplicates_multicall_subjects() {
    let c = config();
    let p = c.pin(&[node(transfer(), vec![0]), node(transfer(), vec![1])], "p");
    assert_eq!(p.calls.len(), 1);
    assert_eq!(p.calls[0]["params"]["actionPaths"], json!(["/0", "/1"]));
    assert_eq!(p.calls[0]["params"]["subject"]["token"], addr(4));
    let mut wrong = transfer();
    wrong["token"]["key"]["chain"] = json!("eip155:1");
    let p = c.pin(&[node(wrong, vec![])], "p");
    assert_eq!(
        p.evaluate("p", None, NOW, NOW + 10000)["status"],
        "unsupported"
    );
}

fn swap() -> Value {
    json!({"domain":"amm","action":"swap","venue":{"name":"uniswap_v2","chain":"eip155:91342","pool":addr(5),"factory":addr(6)},
        "params":{"token_in":{"key":{"standard":"erc20","chain":"eip155:91342","address":addr(7)}},
            "token_out":{"key":{"standard":"erc20","chain":"eip155:91342","address":addr(4)}},
            "direction":{"kind":"exact_input","amount_in":"0x1","min_amount_out":"0x1"},"recipient":addr(8)}})
}
#[test]
fn swap_binds_pool_factory_quote_and_rejects_route_ambiguity() {
    let c = config();
    assert_eq!(c.pin(&[node(swap(), vec![])], "p").calls.len(), 1);
    for (path, value) in [
        ("/venue/pool", json!(addr(9))),
        ("/venue/factory", json!(addr(9))),
        ("/params/token_in/key/address", json!(addr(9))),
    ] {
        let mut body = swap();
        *body.pointer_mut(path).unwrap() = value;
        assert_eq!(
            c.pin(&[node(body, vec![])], "p")
                .evaluate("p", None, NOW, NOW + 1000)["status"],
            "unsupported",
            "{path}"
        );
    }
}

#[test]
fn config_rejects_unbounded_calls_duplicate_scopes_and_invalid_finality() {
    let mut c = config();
    c.limits.timeout_ms = 60001;
    assert!(c.validate().is_err());
    let mut c = config();
    c.scopes.push(c.scopes[0].clone());
    assert!(c.validate().is_err());
    let mut c = config();
    c.trust.finality = "latest".into();
    assert!(c.validate().is_err());
}

#[test]
fn accepts_the_same_contract_vector_as_the_eas_typescript_codec() {
    let vector: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../contracts/kkori-v1/vector.json"
    )))
    .unwrap();
    let attestation: Attestation = serde_json::from_value(vector["attestation"].clone()).unwrap();
    let scope: Scope = serde_json::from_value(vector["scope"].clone()).unwrap();
    let mut p = plan();
    p.config.trust.schema_uid = attestation.schema_uid.clone();
    p.config.trust.attester = attestation.attester.clone();
    p.config.trust.policy_version = attestation.data.policy_version.clone();
    p.config.trust.policy_hash = attestation.data.policy_hash.clone();
    p.config.trust.config_hash = attestation.data.config_hash.clone();
    p.config.trust.engine_version = attestation.data.engine_version.clone();
    p.config.limits.max_observation_age_ms = 600000;
    p.targets[0].scope = scope.clone();
    let now = 1_700_000_000_000u64;
    let f = json!({"verification":"verified","subject":scope,"trustRevision":"test-1","verifiedAt":now,
        "anchor":{"number":"100","hash":hash(5),"timestampMs":now-1000,"finality":"finalized"},
        "evidenceHash":attestation.data.evidence_hash,"latestSequence":attestation.data.sequence,"attestation":attestation});
    let report = p.evaluate("p", Some(&batch(f)), now, now + 20000);
    assert_eq!(report["status"], "verified", "{report}");
    assert_eq!(report["targets"][0]["certificate"], vector["certificate"]);
}
