//! Nested call routing; children share the original traversal budget.
use super::*;

impl DecoderRegistry {
    /// Self multicall uses the current absolute frame and shared request budget.
    // Like the call-array helper, plus the shared target needed by self calls.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_multicall_recurse_body_with_context(
        &self,
        chain_id: u64,
        to: &str,
        submitter: &str,
        submitted_at: u64,
        args_json: &serde_json::Value,
        emit: &serde_json::Value,
        traversal: &mut TransactionTraversal,
        frame: &TransactionFrame,
    ) -> Result<v3_action::ActionBody, EngineErrorDto> {
        let recurse_rule_id = emit
            .get("recurse_rule_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if recurse_rule_id != "self_array_bytes_last_arg" {
            return Err(EngineErrorDto::new(
                "build_multicall_failed",
                format!(
                    "unsupported multicall recurse_rule_id {recurse_rule_id:?} \
                     (only self_array_bytes_last_arg)"
                ),
            ));
        }

        let inner_calls_value = if let Some(recurse_arg) =
            emit.get("recurse_arg").and_then(serde_json::Value::as_str)
        {
            args_json.get(recurse_arg).ok_or_else(|| {
                EngineErrorDto::new(
                    "build_multicall_failed",
                    format!("multicall_recurse: recurse_arg {recurse_arg:?} not found"),
                )
            })?
        } else {
            // self_array_bytes_last_arg → exactly one array-valued argument (the
            // `bytes[]`). A `uint256 deadline` sibling renders as a decimal string,
            // never an array, so the array arg is unambiguous for every existing
            // simple multicall shape.
            let Some(obj) = args_json.as_object() else {
                return Err(EngineErrorDto::new(
                    "build_multicall_failed",
                    "multicall_recurse: no bytes[] array argument".to_string(),
                ));
            };
            let mut array_args = obj.values().filter(|v| v.is_array());
            match (array_args.next(), array_args.next()) {
                (Some(single), None) => single,
                (None, _) => {
                    return Err(EngineErrorDto::new(
                        "build_multicall_failed",
                        "multicall_recurse: no bytes[] array argument".to_string(),
                    ));
                }
                (Some(_), Some(_)) => {
                    return Err(EngineErrorDto::new(
                        "build_multicall_failed",
                        "multicall_recurse: ambiguous (multiple array arguments)".to_string(),
                    ));
                }
            }
        };
        let inner_calls = inner_calls_value.as_array().ok_or_else(|| {
            EngineErrorDto::new(
                "build_multicall_failed",
                "multicall_recurse: selected argument is not a bytes[] array".to_string(),
            )
        })?;

        let mut actions = Vec::new();
        for (index, item) in inner_calls.iter().enumerate() {
            let inner_hex = item.as_str().ok_or_else(|| {
                EngineErrorDto::new(
                    "build_multicall_failed",
                    format!("multicall child #{index} is not a hex string"),
                )
            })?;
            // Preserve existing self semantics: children have no independent value.
            let input = child_transaction(chain_id, to, inner_hex, "0", submitter, submitted_at);
            let child = frame.child(TransactionCallPathDto::SelfCall { index });
            actions.extend(self.process_multicall_child(&input, traversal, &child, index, false)?);
        }
        if actions.is_empty() {
            return Err(EngineErrorDto::new(
                "build_multicall_failed",
                "multicall_recurse: no inner leg produced a policy-visible action".to_string(),
            ));
        }
        Ok(v3_action::ActionBody::Multicall { actions })
    }

    /// Call[] keeps each tuple's target, bytes and value. The first 64 input calls
    /// are eligible for dispatch; later calls remain opaque in the same order.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_multicall_call_array_body_with_context(
        &self,
        chain_id: u64,
        submitter: &str,
        submitted_at: u64,
        args_json: &serde_json::Value,
        emit: &serde_json::Value,
        traversal: &mut TransactionTraversal,
        frame: &TransactionFrame,
    ) -> Result<v3_action::ActionBody, EngineErrorDto> {
        // Select the `Call[]` argument: an explicit `recurse_arg` name, else the single
        // array-valued argument (the bundle is the only array for `multicall(Call[])`).
        let bundle_value = if let Some(recurse_arg) =
            emit.get("recurse_arg").and_then(serde_json::Value::as_str)
        {
            args_json.get(recurse_arg).ok_or_else(|| {
                EngineErrorDto::new(
                    "build_multicall_failed",
                    format!("multicall_call_array: recurse_arg {recurse_arg:?} not found"),
                )
            })?
        } else {
            let Some(obj) = args_json.as_object() else {
                return Err(EngineErrorDto::new(
                    "build_multicall_failed",
                    "multicall_call_array: no Call[] array argument".to_string(),
                ));
            };
            let mut array_args = obj.values().filter(|v| v.is_array());
            match (array_args.next(), array_args.next()) {
                (Some(single), None) => single,
                (None, _) => {
                    return Err(EngineErrorDto::new(
                        "build_multicall_failed",
                        "multicall_call_array: no Call[] array argument".to_string(),
                    ));
                }
                (Some(_), Some(_)) => {
                    return Err(EngineErrorDto::new(
                        "build_multicall_failed",
                        "multicall_call_array: ambiguous (multiple array arguments)".to_string(),
                    ));
                }
            }
        };
        let legs = bundle_value.as_array().ok_or_else(|| {
            EngineErrorDto::new(
                "build_multicall_failed",
                "multicall_call_array: selected argument is not a Call[] array".to_string(),
            )
        })?;

        let actions =
            self.process_call_legs(chain_id, submitter, submitted_at, legs, traversal, frame)?;
        if actions.is_empty() {
            return Err(EngineErrorDto::new(
                "build_multicall_failed",
                "multicall_call_array: no inner leg produced a policy-visible action".to_string(),
            ));
        }
        Ok(v3_action::ActionBody::Multicall { actions })
    }

    pub(super) fn process_multicall_child(
        &self,
        input: &DeclarativeRouteRequestV3InputDto,
        traversal: &mut TransactionTraversal,
        frame: &TransactionFrame,
        index: usize,
        call_array: bool,
    ) -> Result<Vec<v3_action::ActionBody>, EngineErrorDto> {
        let limit = if index >= MAX_MULTICALL_CHILDREN {
            Some(TransactionDiagnosticCodeDto::ChildLimit)
        } else {
            traversal.enter(frame)
        };
        if let Some(code) = limit {
            return Ok(vec![opaque_call(input, traversal, frame, code, None)?]);
        }
        let label = if call_array {
            "multicall_call_array leg"
        } else {
            "multicall child"
        };
        let bytes = hex::decode(input.calldata.strip_prefix("0x").unwrap_or(&input.calldata))
            .map_err(|error| {
                EngineErrorDto::new(
                    "build_multicall_failed",
                    format!("{label} #{index} not hex: {error}"),
                )
            })?;
        if bytes.len() < 4 {
            if !call_array {
                return Err(EngineErrorDto::new(
                    "build_multicall_failed",
                    format!("multicall child #{index} calldata < 4 bytes"),
                ));
            }
            return Ok(vec![opaque_call(
                input,
                traversal,
                frame,
                TransactionDiagnosticCodeDto::ShortCalldata,
                None,
            )?]);
        }
        let selector = format!("0x{}", hex::encode(&bytes[..4]));
        let mut child = child_transaction(
            input.chain_id,
            &input.to,
            &input.calldata,
            &input.value,
            &input.submitter,
            input.submitted_at,
        );
        child.selector = selector.clone();
        let result = match self.route_transaction(&child, traversal, frame.clone()) {
            Ok(result) => result,
            Err(error) => {
                let code = match error.kind.as_str() {
                    "no_declarative_v3_mapper" => {
                        Some(TransactionDiagnosticCodeDto::UnregisteredCall)
                    }
                    "route_failed" => Some(TransactionDiagnosticCodeDto::RouteNotApplicable),
                    _ => None,
                };
                if let Some(code) = code {
                    // route_failed has no successful decoder result; do not invent
                    // an ID or interpret the skipped input to obtain one.
                    return Ok(vec![opaque_call(input, traversal, frame, code, None)?]);
                }
                return Err(EngineErrorDto::new(
                    "build_multicall_failed",
                    format!(
                        "{label} #{index} ({selector}): {}: {}",
                        error.kind, error.message
                    ),
                ));
            }
        };
        let mut actions = Vec::new();
        for action in result.actions {
            if call_array && is_unresolved_metamorpho_underlying(&action.body) {
                return Err(EngineErrorDto::new("build_multicall_failed", format!(
                    "multicall_call_array leg #{index}: MetaMorpho vault underlying unresolved (vault outside the committed snapshot) — refusing a 0x0-asset decode"
                )));
            }
            actions.push(action.body);
        }
        Ok(actions)
    }

    pub(super) fn process_call_legs(
        &self,
        chain_id: u64,
        submitter: &str,
        submitted_at: u64,
        legs: &[serde_json::Value],
        traversal: &mut TransactionTraversal,
        frame: &TransactionFrame,
    ) -> Result<Vec<v3_action::ActionBody>, EngineErrorDto> {
        let mut actions = Vec::new();
        for (index, leg) in legs.iter().enumerate() {
            let fields = leg.as_array().ok_or_else(|| {
                EngineErrorDto::new(
                    "build_multicall_failed",
                    format!("multicall_call_array leg #{index} is not a Call tuple array"),
                )
            })?;
            let to = fields
                .first()
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    EngineErrorDto::new(
                        "build_multicall_failed",
                        format!("multicall_call_array leg #{index} missing tuple field 0 (to)"),
                    )
                })?;
            let data = fields
                .get(1)
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    EngineErrorDto::new(
                        "build_multicall_failed",
                        format!("multicall_call_array leg #{index} missing tuple field 1 (data)"),
                    )
                })?;
            let value = fields
                .get(2)
                .and_then(serde_json::Value::as_str)
                .unwrap_or("0");
            let input = child_transaction(chain_id, to, data, value, submitter, submitted_at);
            let child = frame.child(TransactionCallPathDto::Call { index });
            actions.extend(self.process_multicall_child(&input, traversal, &child, index, true)?);
        }
        Ok(actions)
    }

    pub(super) fn process_reenter_callback(
        &self,
        input: &DeclarativeRouteRequestV3InputDto,
        callback: &str,
        decoder_id: &str,
        traversal: &mut TransactionTraversal,
        frame: &TransactionFrame,
    ) -> Result<Vec<v3_action::ActionBody>, EngineErrorDto> {
        if callback.strip_prefix("0x").unwrap_or(callback).is_empty() {
            return Ok(Vec::new());
        }
        let callback_frame = frame.child(TransactionCallPathDto::Callback);
        if let Some(code) = traversal.enter(&callback_frame) {
            // Raw abi.encode(Call[]) has no independent target/value. Preserve its
            // bytes in the supplying call's context; the path identifies this as
            // an opaque callback, not a fabricated ordinary EVM call.
            let opaque = child_transaction(
                input.chain_id,
                &input.to,
                callback,
                &input.value,
                &input.submitter,
                input.submitted_at,
            );
            return Ok(vec![opaque_call(
                &opaque,
                traversal,
                &callback_frame,
                code,
                Some(decoder_id),
            )?]);
        }
        match decode_reenter_call_array(callback)? {
            Some(legs) => self.process_call_legs(
                input.chain_id,
                &input.submitter,
                input.submitted_at,
                &legs,
                traversal,
                &callback_frame,
            ),
            None => Ok(Vec::new()),
        }
    }

    // Existing focused unit tests enter the same implementation with a fresh root
    // context. Production recursion only uses the explicit context variants.
    #[cfg(test)]
    pub(super) fn build_multicall_recurse_body(
        &self,
        chain_id: u64,
        to: &str,
        submitter: &str,
        submitted_at: u64,
        args_json: &serde_json::Value,
        emit: &serde_json::Value,
    ) -> Result<v3_action::ActionBody, EngineErrorDto> {
        let mut traversal = TransactionTraversal::new();
        traversal.active = true;
        self.build_multicall_recurse_body_with_context(
            chain_id,
            to,
            submitter,
            submitted_at,
            args_json,
            emit,
            &mut traversal,
            &TransactionFrame::root().with_manifest(emit),
        )
    }

    #[cfg(test)]
    pub(super) fn build_multicall_call_array_body(
        &self,
        chain_id: u64,
        submitter: &str,
        submitted_at: u64,
        args_json: &serde_json::Value,
        emit: &serde_json::Value,
    ) -> Result<v3_action::ActionBody, EngineErrorDto> {
        let mut traversal = TransactionTraversal::new();
        traversal.active = true;
        self.build_multicall_call_array_body_with_context(
            chain_id,
            submitter,
            submitted_at,
            args_json,
            emit,
            &mut traversal,
            &TransactionFrame::root().with_manifest(emit),
        )
    }
}
