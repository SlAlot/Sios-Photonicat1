// Private IPC from the Sios settings transaction. No HTTP or rpcd method.
// Only the scheduler owns the private file, including during a restore.
use super::*;

fn rules_only(plans: &Plans) -> Value {
    Value::Object(
        plans
            .iter()
            .map(|(k, p)| (k.clone(), json!(p.rules)))
            .collect(),
    )
}

fn check_rule(row: &Value, rule: &Rule) -> Result<()> {
    let op = &rule.operation;
    if op["mode"] == "automatic" {
        return Ok(());
    }
    let model = row["model"].as_str().ok_or_else(changed)?;
    let rat = op["rat"].as_str().ok_or_else(invalid)?;
    controls::validate_preset(model, op)?;
    if op["mode"] == "band" && crate::band_locks::supported(model) {
        // Validation of the manual write normally uses a live firmware
        // mask. Import must not query the radio, so require catalog evidence.
        let allowed = crate::band_locks::allowed(model, rat)?;
        if op["entries"]
            .as_array()
            .ok_or_else(invalid)?
            .iter()
            .any(|item| {
                item["band"]
                    .as_u64()
                    .is_none_or(|band| !allowed.contains(&band))
            })
        {
            return Err(invalid());
        }
        return Ok(());
    }
    if op["mode"] == "cell" {
        RadioControls::check_channels(rat, op)?;
        RadioControls::validate_live(row, op, &Value::Null)?;
    }
    // Validate the wire format without opening a port or sending the command.
    crate::lock_protocol::command(model, op)?;
    Ok(())
}

impl Scheduler {
    pub(crate) fn archive(&self, args: &Value) -> Result<Value> {
        // PrivateStore publishes complete files via rename. A settings
        // revision read should never take the execution slot from a due rule.
        if args["action"] == "snapshot" {
            return Ok(rules_only(&self.load()?));
        }
        let _guard = self.serial.try_lock().map_err(|_| busy())?;
        let mut plans = self.load()?;
        let current = rules_only(&plans);
        let apply = match args["action"].as_str() {
            Some("check") => false,
            Some("restore") => true,
            _ => return Err(invalid()),
        };
        if apply && current != args["previous"] {
            return Err(error("LOCK_PLAN_CHANGED", 409));
        }
        let targets = args["rules"]
            .as_object()
            .filter(|m| !m.is_empty() && m.len() <= 64)
            .ok_or_else(invalid)?;
        if args["rules"].to_string().len() > 16384 {
            return Err(invalid());
        }
        let _gate = self.radio.gate.try_lock().map_err(|_| busy())?;
        self.radio.writable()?;
        let rows = self.radio.source.modems()?;
        let mut bound = Vec::new();
        for (id, values) in targets {
            if !lock_schedule::valid_request(&json!({"modem":id,"previous":[],"rules":values})) {
                return Err(invalid());
            }
            let row = rows
                .iter()
                .find(|r| target(r).as_ref().ok() == Some(id))
                .ok_or_else(changed)?;
            RadioControls::unique(&rows, row)?;
            let rules = lock_schedule::parse(values, |_| true).ok_or_else(invalid)?;
            for rule in &rules {
                check_rule(row, rule)?;
            }
            // Exports omit empty plans. Only the explicit editor may clear one.
            if rules.is_empty() {
                return Err(invalid());
            }
            bound.push((id, row));
            let entry = plans.entry(id.clone()).or_default();
            entry.rules = rules;
            entry.result = None;
        }
        if apply {
            let fresh = self.radio.source.modems()?;
            for (id, old) in &bound {
                let row = fresh
                    .iter()
                    .find(|r| target(r).as_ref().ok() == Some(*id))
                    .ok_or_else(changed)?;
                RadioControls::unique(&fresh, row)?;
                if signature(row)? != signature(old)? || row["sampleEpoch"] != old["sampleEpoch"] {
                    return Err(changed());
                }
            }
        }
        // Never import execution history. Even a rule for this exact minute
        // must wait for its next occurrence. Keep any local anti-replay mark.
        let now = (self.clock)().ok_or_else(busy)?;
        for (id, _) in bound {
            if let Some(plan) = plans.get_mut(id) {
                if plan.watermark < now.label {
                    plan.watermark = now.label.clone();
                }
            }
        }
        if serde_json::to_vec(&plans).map_err(|_| storage())?.len() > 16384 {
            return Err(storage());
        }
        let expected = rules_only(&plans);
        if apply {
            self.store(&plans)?;
            if rules_only(&self.load()?) != expected {
                return Err(storage());
            }
        }
        Ok(expected)
    }
}
