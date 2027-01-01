// =============================================================================
// HYDRA-UMC-SWARM-SYNC - src/typed.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0 - see LICENSE
// =============================================================================
//! Typed values: what a node replicates under the key `robot_state/<robot_id>` is a `RobotState` of the SDK, not a free string.
//!
//! The map itself stays a map of strings (it merges any key), but a value under the prefix `robot_state/` is checked, before it
//! touches the map, against the `RobotState` contract of the SDK (vendored under `schemas/`, Draft 2020-12, formats checked): it is
//! JSON, it passes the schema, its `robot_id` is the one in the key and the quaternion of its pose has length 1. A deletion
//! (a tombstone) has no value and is always accepted. Every other key is untouched.
//!
//! Two more kinds of value are typed, the ones a pair of orchestrators needs to share: `mission/<mission_id>` (a `MissionRecord`) and
//! `zone_reservation/<zone_id>` (a `ZoneReservation`). Both carry an `attempt`, the fencing token: the attempt is also the GENERATION of
//! the entry (`attempt + 1`, since generations start at 1), and the generation is compared before the time. So the record of a newer
//! attempt wins over any record of an older one whatever their clocks say, and a node that was cut off and writes late with its old
//! attempt loses on every node once the two meet again. A write whose generation is not `attempt + 1` is refused.

use std::sync::OnceLock;

use jsonschema::Validator;
use serde_json::Value;

/// The keys that hold a robot state start with this.
pub const ROBOT_STATE_PREFIX: &str = "robot_state/";
/// The keys that hold a mission start with this.
pub const MISSION_PREFIX: &str = "mission/";
/// The keys that hold the reservation of a work zone start with this.
pub const ZONE_PREFIX: &str = "zone_reservation/";

/// The statuses of a mission (the lifecycle of the orchestrator).
pub const MISSION_STATUSES: [&str; 6] = [
    "queued",
    "assigned",
    "running",
    "completed",
    "failed",
    "cancelled",
];
const MAX_ID_BYTES: usize = 64;

const ROBOT_STATE_SCHEMA: &str = include_str!("../schemas/robot-state.schema.json");

/// How far from 1 the length of a unit quaternion may be (the same tolerance as the SDK clients).
const QUATERNION_TOLERANCE: f64 = 1e-6;

fn validator() -> &'static Validator {
    static VALIDATOR: OnceLock<Validator> = OnceLock::new();
    VALIDATOR.get_or_init(|| {
        let schema: Value = serde_json::from_str(ROBOT_STATE_SCHEMA)
            .unwrap_or_else(|error| panic!("the vendored robot state schema is not JSON: {error}"));
        jsonschema::draft202012::options()
            .should_validate_formats(true)
            .build(&schema)
            .unwrap_or_else(|error| {
                panic!("the vendored robot state schema does not compile: {error}")
            })
    })
}

fn short_text<'a>(object: &'a Value, field: &str) -> Result<&'a str, String> {
    match object.get(field).and_then(Value::as_str) {
        Some(text) if !text.trim().is_empty() && text.len() <= MAX_ID_BYTES => Ok(text),
        _ => Err(format!(
            "{field} must be a non-empty text of at most {MAX_ID_BYTES} bytes"
        )),
    }
}

fn whole_number(object: &Value, field: &str) -> Result<u64, String> {
    object
        .get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{field} must be a whole number, zero or more"))
}

fn only_fields(object: &Value, allowed: &[&str]) -> Result<(), String> {
    let Some(map) = object.as_object() else {
        return Err("it must be a JSON object".to_string());
    };
    for name in map.keys() {
        if !allowed.contains(&name.as_str()) {
            return Err(format!("unknown field {name:?}"));
        }
    }
    Ok(())
}

/// The attempt of a mission or a zone reservation (its fencing token), checked against its key. `Ok(None)` for a key that is neither.
fn fenced_attempt(key: &str, value: &str) -> Result<Option<u64>, String> {
    let (id_field, id, kind) = if let Some(id) = key.strip_prefix(MISSION_PREFIX) {
        ("mission_id", id, "mission")
    } else if let Some(id) = key.strip_prefix(ZONE_PREFIX) {
        ("zone_id", id, "zone reservation")
    } else {
        return Ok(None);
    };
    let record: Value =
        serde_json::from_str(value).map_err(|error| format!("a {kind} must be JSON: {error}"))?;
    let check = || -> Result<u64, String> {
        if kind == "mission" {
            only_fields(&record, &["mission_id", "status", "owner", "attempt"])?;
            let status = short_text(&record, "status")?;
            if !MISSION_STATUSES.contains(&status) {
                return Err(format!(
                    "status {status:?} is not one of {MISSION_STATUSES:?}"
                ));
            }
            short_text(&record, "owner")?;
        } else {
            only_fields(&record, &["zone_id", "holder", "attempt", "expires_at_ms"])?;
            short_text(&record, "holder")?;
            whole_number(&record, "expires_at_ms")?;
        }
        if short_text(&record, id_field)? != id {
            return Err(format!("{id_field} is not {id:?}, the one of the key"));
        }
        whole_number(&record, "attempt")
    };
    check()
        .map(Some)
        .map_err(|reason| format!("not a valid {kind}: {reason}"))
}

/// The generation an entry of `key` must carry for its `value`: `attempt + 1` for a mission or a zone reservation, None for any other
/// key. A value that is not a valid record is an error.
pub fn required_generation(key: &str, value: &str) -> Result<Option<u64>, String> {
    Ok(fenced_attempt(key, value)?.map(|attempt| attempt.saturating_add(1)))
}

/// Refuses an entry of a mission or a zone reservation whose generation is not `attempt + 1` (see the module docs).
pub fn check_generation(key: &str, value: &str, generation: u64) -> Result<(), String> {
    match required_generation(key, value)? {
        Some(required) if required != generation => Err(format!(
            "the generation of a record is its attempt plus one ({required}), not {generation}"
        )),
        _ => Ok(()),
    }
}

/// The `updated_at_utc` of a robot state in milliseconds since 1970, None when it is not there or not an RFC 3339 date and time.
pub fn updated_at_ms(value: &str) -> Option<u64> {
    let state: Value = serde_json::from_str(value).ok()?;
    rfc3339_ms(state.get("updated_at_utc")?.as_str()?)
}

fn rfc3339_ms(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || !text.is_ascii() {
        return None;
    }
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let mut at = 19;
    let mut millis = 0;
    if bytes[at] == b'.' {
        at += 1;
        let mut scale = 100;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            millis += i64::from(bytes[at] - b'0') * scale;
            scale /= 10;
            at += 1;
        }
    }
    let offset_minutes = match *bytes.get(at)? {
        b'Z' | b'z' => 0,
        sign @ (b'+' | b'-') => {
            let minutes = number(at + 1, at + 3)? * 60 + number(at + 4, at + 6)?;
            if sign == b'+' {
                minutes
            } else {
                -minutes
            }
        }
        _ => return None,
    };
    // days since 1970-01-01 of a date of the Gregorian calendar, with March as the first month of the year
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let year_of_era = y - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let seconds = days * 86_400 + hour * 3_600 + (minute - offset_minutes) * 60 + second;
    u64::try_from(seconds * 1_000 + millis).ok()
}

/// Why `value` cannot be the value of `key`; `Ok` for a key that is not typed (the map is untyped there) or a valid one.
pub fn check_value(key: &str, value: &str) -> Result<(), String> {
    fenced_attempt(key, value)?;
    let Some(robot_id) = key.strip_prefix(ROBOT_STATE_PREFIX) else {
        return Ok(());
    };
    let state: Value = serde_json::from_str(value)
        .map_err(|error| format!("a robot state must be JSON: {error}"))?;
    let mut problems: Vec<String> = validator()
        .iter_errors(&state)
        .map(|error| {
            let at = error.instance_path().to_string();
            if at.is_empty() {
                error.to_string()
            } else {
                format!("{at}: {error}")
            }
        })
        .collect();
    problems.sort();
    problems.dedup();
    if problems.is_empty() {
        if state.get("robot_id").and_then(Value::as_str) != Some(robot_id) {
            problems.push(format!(
                "robot_id is not {robot_id:?}, the robot of the key"
            ));
        }
        let orientation = state.get("pose").and_then(|pose| pose.get("orientation"));
        if let Some(orientation) = orientation {
            let part = |name: &str| orientation.get(name).and_then(Value::as_f64);
            if let (Some(w), Some(x), Some(y), Some(z)) =
                (part("w"), part("x"), part("y"), part("z"))
            {
                let length = (w * w + x * x + y * y + z * z).sqrt();
                if !length.is_finite() || (length - 1.0).abs() > QUATERNION_TOLERANCE {
                    problems.push(format!(
                        "the quaternion of the pose has length {length}, not 1"
                    ));
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("not a valid robot state: {}", problems.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = r#"{"schema_version": "1.0", "robot_id": "arm-1", "state": "busy", "updated_at_utc": "2024-01-01T00:00:00Z",
        "battery_percent": 80, "pose": {"schema_version": "1.0", "frame": "base", "position": {"x": 0, "y": 0, "z": 0.3}, "orientation": {"w": 1, "x": 0, "y": 0, "z": 0}}}"#;

    #[test]
    fn a_valid_robot_state_is_accepted() {
        assert_eq!(check_value("robot_state/arm-1", VALID), Ok(()));
    }

    #[test]
    fn the_time_of_a_robot_state_is_read_in_every_form_of_the_date() {
        let at = |text: &str| updated_at_ms(&format!(r#"{{"updated_at_utc": "{text}"}}"#));
        assert_eq!(at("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(at("1970-01-01T00:00:01.5z"), Some(1_500));
        assert_eq!(at("1970-01-01T00:00:00.0625Z"), Some(62));
        assert_eq!(at("2024-03-01T00:00:00Z"), Some(1_709_251_200_000));
        assert_eq!(at("2024-02-29T23:00:00-01:00"), Some(1_709_251_200_000));
        assert_eq!(at("2024-03-01T01:30:00+01:30"), Some(1_709_251_200_000));
        assert_eq!(at("2024-03-01T00:00:00"), None);
        assert_eq!(at("2024-03-01T00:00:00.5"), None);
        assert_eq!(at("2024-03-01T00:00:00 "), None);
        assert_eq!(at("not a date"), None);
        assert_eq!(at("1969-12-31T23:59:59Z"), None);
        assert_eq!(updated_at_ms("{}"), None);
    }

    #[test]
    fn other_keys_are_not_typed() {
        assert_eq!(check_value("robot-1", "estop-cleared"), Ok(()));
        assert_eq!(check_value("missions/m-1", "anything at all"), Ok(()));
        assert_eq!(check_value("robot_states/x", "not json"), Ok(()));
    }

    #[test]
    fn a_free_string_or_broken_json_under_the_prefix_is_refused() {
        assert!(check_value("robot_state/arm-1", "estop-cleared")
            .unwrap_err()
            .contains("must be JSON"));
        assert!(check_value("robot_state/arm-1", "").is_err());
        assert!(check_value("robot_state/arm-1", "[]").is_err());
    }

    #[test]
    fn a_state_that_breaks_the_contract_is_described() {
        let bad = VALID
            .replace("busy", "sleeping")
            .replace("2024-01-01T00:00:00Z", "later");
        let why = check_value("robot_state/arm-1", &bad).unwrap_err();
        assert!(why.contains("/state"), "{why}");
        assert!(why.contains("/updated_at_utc"), "{why}");
        let battery = VALID.replace("80", "180");
        assert!(check_value("robot_state/arm-1", &battery)
            .unwrap_err()
            .contains("battery_percent"));
    }

    #[test]
    fn the_robot_of_the_key_and_the_robot_of_the_value_must_match() {
        let why = check_value("robot_state/arm-2", VALID).unwrap_err();
        assert!(why.contains("the robot of the key"), "{why}");
    }

    #[test]
    fn the_pose_quaternion_must_have_unit_length() {
        let bad = VALID.replace(r#""w": 1, "x": 0"#, r#""w": 1, "x": 1"#);
        assert!(check_value("robot_state/arm-1", &bad)
            .unwrap_err()
            .contains("not 1"));
    }

    const MISSION: &str = r#"{"mission_id":"m-1","status":"running","owner":"orch-a","attempt":0}"#;
    const ZONE: &str =
        r#"{"zone_id":"cell-2","holder":"arm-1","attempt":3,"expires_at_ms":1700000005000}"#;

    #[test]
    fn a_mission_and_a_zone_reservation_are_typed() {
        assert_eq!(check_value("mission/m-1", MISSION), Ok(()));
        assert_eq!(check_value("zone_reservation/cell-2", ZONE), Ok(()));
        assert!(check_value("mission/m-1", "running")
            .unwrap_err()
            .contains("must be JSON"));
        // the id of the value is the one of the key
        assert!(check_value("mission/m-2", MISSION)
            .unwrap_err()
            .contains("the one of the key"));
        assert!(check_value("zone_reservation/cell-9", ZONE)
            .unwrap_err()
            .contains("the one of the key"));
        // a status outside the lifecycle, an unknown field, a missing or negative attempt, an empty owner
        for bad in [
            MISSION.replace("running", "sleeping"),
            MISSION.replace("\"attempt\":0", "\"attempt\":0,\"extra\":1"),
            MISSION.replace("\"attempt\":0", "\"attempt\":-1"),
            MISSION.replace(",\"attempt\":0", ""),
            MISSION.replace("orch-a", " "),
            MISSION.replace("\"attempt\":0", "\"attempt\":1.5"),
        ] {
            assert!(check_value("mission/m-1", &bad).is_err(), "{bad}");
        }
        assert!(check_value(
            "zone_reservation/cell-2",
            &ZONE.replace(",\"expires_at_ms\":1700000005000", "")
        )
        .is_err());
        assert!(check_value(
            "zone_reservation/cell-2",
            &ZONE.replace("arm-1", &"h".repeat(65))
        )
        .is_err());
    }

    #[test]
    fn the_generation_of_a_record_is_its_attempt_plus_one() {
        assert_eq!(required_generation("mission/m-1", MISSION), Ok(Some(1)));
        assert_eq!(
            required_generation("zone_reservation/cell-2", ZONE),
            Ok(Some(4))
        );
        assert_eq!(required_generation("robot-1", "free text"), Ok(None));
        assert_eq!(check_generation("mission/m-1", MISSION, 1), Ok(()));
        assert!(check_generation("mission/m-1", MISSION, 2)
            .unwrap_err()
            .contains("attempt plus one (1)"));
        assert_eq!(check_generation("other", "x", 7), Ok(()));
    }

    #[test]
    fn the_record_the_orchestrator_exports_is_valid_and_its_generation_is_the_one_it_states() {
        // The same text is produced by HYDRA-UMC-ORCHESTRATOR (src/replica.rs): the two repositories agree on it.
        let from_orchestrator =
            r#"{"mission_id":"m-1","status":"running","owner":"node-a","attempt":1}"#;
        assert_eq!(check_value("mission/m-1", from_orchestrator), Ok(()));
        assert_eq!(
            check_generation("mission/m-1", from_orchestrator, 2),
            Ok(())
        );
        let queued = r#"{"mission_id":"m-2","status":"queued","owner":"orch-a","attempt":0}"#;
        assert_eq!(check_generation("mission/m-2", queued, 1), Ok(()));
    }

    fn mission_json(id: &str, owner: &str, attempt: &str) -> String {
        format!(
            r#"{{"mission_id":"{id}","status":"running","owner":"{owner}","attempt":{attempt}}}"#
        )
    }

    #[test]
    fn an_id_is_limited_in_bytes_not_in_characters() {
        let key = "mission/m-1";
        // exactly 64 bytes passes, 65 does not
        assert_eq!(
            check_value(key, &mission_json("m-1", &"o".repeat(64), "0")),
            Ok(())
        );
        assert!(check_value(key, &mission_json("m-1", &"o".repeat(65), "0")).is_err());
        // two bytes per character: 32 characters are 64 bytes, 33 are 66
        assert_eq!(
            check_value(key, &mission_json("m-1", &"\u{e9}".repeat(32), "0")),
            Ok(())
        );
        assert!(check_value(key, &mission_json("m-1", &"\u{e9}".repeat(33), "0")).is_err());
        // the id of the key itself is held to the same limit
        let long_id = "a".repeat(64);
        let long_key = format!("mission/{long_id}");
        assert_eq!(
            check_value(&long_key, &mission_json(&long_id, "o", "0")),
            Ok(())
        );
        let too_long = "a".repeat(65);
        let too_long_key = format!("mission/{too_long}");
        assert!(check_value(&too_long_key, &mission_json(&too_long, "o", "0")).is_err());
        // an owner that is only an escaped tab or a space is empty once trimmed
        for blank in [r"\t", r"\n", " ", r"\u00a0"] {
            let why = check_value(key, &mission_json("m-1", blank, "0")).unwrap_err();
            assert!(why.contains("non-empty"), "{blank}: {why}");
        }
    }

    #[test]
    fn the_empty_id_of_a_key_is_refused() {
        let why = check_value("mission/", &mission_json("", "o", "0")).unwrap_err();
        assert!(why.contains("non-empty"), "{why}");
        let why = check_value("robot_state/", VALID).unwrap_err();
        assert!(why.contains("the robot of the key"), "{why}");
        assert!(check_value("robot_state/arm-1/extra", VALID).is_err());
    }

    #[test]
    fn the_attempt_is_a_whole_number_of_the_u64_range() {
        let key = "mission/m-1";
        for bad in [
            "true",
            "null",
            "\"1\"",
            "1.0",
            "1e0",
            "-1",
            "[1]",
            "18446744073709551616",
        ] {
            let why = check_value(key, &mission_json("m-1", "o", bad)).unwrap_err();
            assert!(
                why.contains("attempt must be a whole number"),
                "{bad}: {why}"
            );
        }
        // the largest attempt is accepted and its generation does not wrap around
        let largest = mission_json("m-1", "o", "18446744073709551615");
        assert_eq!(check_value(key, &largest), Ok(()));
        assert_eq!(required_generation(key, &largest), Ok(Some(u64::MAX)));
        assert_eq!(check_generation(key, &largest, u64::MAX), Ok(()));
        assert!(check_generation(key, &largest, 1).is_err());
    }

    #[test]
    fn a_record_that_is_not_an_object_is_refused_with_the_kind_in_the_message() {
        for text in ["[]", "null", "5", "\"x\"", "true"] {
            let why = check_value("mission/m-1", text).unwrap_err();
            assert!(why.starts_with("not a valid mission:"), "{text}: {why}");
            assert!(why.contains("it must be a JSON object"), "{text}: {why}");
            let why = check_value("zone_reservation/cell-2", text).unwrap_err();
            assert!(
                why.starts_with("not a valid zone reservation:"),
                "{text}: {why}"
            );
        }
        for text in ["", " ", "{", "{\"mission_id\":"] {
            let why = check_value("mission/m-1", text).unwrap_err();
            assert!(why.contains("a mission must be JSON"), "{text:?}: {why}");
        }
    }

    #[test]
    fn a_final_newline_is_accepted_and_text_after_the_json_is_not() {
        assert_eq!(check_value("mission/m-1", &format!("{MISSION}\n")), Ok(()));
        assert_eq!(
            check_value("mission/m-1", &format!("\r\n {MISSION}\r\n")),
            Ok(())
        );
        assert_eq!(
            check_value("zone_reservation/cell-2", &format!("{ZONE}\n")),
            Ok(())
        );
        assert_eq!(
            check_value("robot_state/arm-1", &format!("{VALID}\n")),
            Ok(())
        );
        let why = check_value("mission/m-1", &format!("{MISSION} x")).unwrap_err();
        assert!(why.contains("must be JSON"), "{why}");
        assert!(check_value("mission/m-1", &format!("{MISSION}{MISSION}")).is_err());
    }

    #[test]
    fn the_fields_of_a_record_must_have_their_json_type() {
        for bad in [
            MISSION.replace("\"running\"", "5"),
            MISSION.replace("\"orch-a\"", "null"),
            MISSION.replace("\"m-1\"", "1"),
            MISSION.replace("\"running\"", "true"),
        ] {
            assert!(check_value("mission/m-1", &bad).is_err(), "{bad}");
        }
        // the expiry of a reservation is a whole number of milliseconds, zero included
        let zero = ZONE.replace("1700000005000", "0");
        assert_eq!(check_value("zone_reservation/cell-2", &zero), Ok(()));
        for bad in ["true", "\"1\"", "-1", "1.5", "1e3", "null"] {
            let text = ZONE.replace("1700000005000", bad);
            let why = check_value("zone_reservation/cell-2", &text).unwrap_err();
            assert!(
                why.contains("expires_at_ms must be a whole number"),
                "{bad}: {why}"
            );
        }
        let why = check_value(
            "zone_reservation/cell-2",
            &ZONE.replace("\"holder\":\"arm-1\"", "\"holder\":7"),
        )
        .unwrap_err();
        assert!(why.contains("holder must be a non-empty text"), "{why}");
    }

    #[test]
    fn an_unknown_field_is_named_before_any_other_problem() {
        let both = MISSION
            .replace("m-1", "m-9")
            .replace("\"attempt\":0", "\"attempt\":0,\"extra\":1");
        let why = check_value("mission/m-1", &both).unwrap_err();
        assert!(why.contains("unknown field \"extra\""), "{why}");
        // a zone reservation does not accept the fields of a mission
        let why = check_value(
            "zone_reservation/cell-2",
            &ZONE.replace("\"attempt\":3", "\"attempt\":3,\"owner\":\"x\""),
        )
        .unwrap_err();
        assert!(why.contains("unknown field \"owner\""), "{why}");
    }

    #[test]
    fn a_generation_is_checked_against_the_attempt_at_its_edges() {
        let why = check_generation("mission/m-1", MISSION, 0).unwrap_err();
        assert!(why.contains("(1), not 0"), "{why}");
        assert_eq!(check_generation("zone_reservation/cell-2", ZONE, 4), Ok(()));
        let why = check_generation("zone_reservation/cell-2", ZONE, 3).unwrap_err();
        assert!(why.contains("(4), not 3"), "{why}");
        // a record that is not valid is an error, never a pass
        let why = check_generation("mission/m-1", "running", 1).unwrap_err();
        assert!(why.contains("must be JSON"), "{why}");
        assert!(required_generation("zone_reservation/cell-2", "[]").is_err());
        // a key that is not typed has no required generation, valid value or not
        assert_eq!(required_generation("robot_state/arm-1", "{"), Ok(None));
        assert_eq!(check_generation("robot_state/arm-1", "{", 0), Ok(()));
    }

    #[test]
    fn the_prefixes_match_exactly() {
        for key in [
            "Mission/m-1",
            "mission-m-1",
            "mission",
            "missions/m-1",
            "ROBOT_STATE/arm-1",
            "robot_state",
            "zone_reservations/z",
            " mission/m-1",
        ] {
            assert_eq!(check_value(key, "not json at all"), Ok(()), "{key}");
            assert_eq!(
                required_generation(key, "not json at all"),
                Ok(None),
                "{key}"
            );
        }
    }

    #[test]
    fn the_quaternion_length_is_held_to_its_tolerance() {
        let with_w = |w: &str| VALID.replace("\"w\": 1,", &format!("\"w\": {w},"));
        // inside 1e-6 of 1, on both sides
        assert_eq!(check_value("robot_state/arm-1", &with_w("1e0")), Ok(()));
        assert_eq!(
            check_value("robot_state/arm-1", &with_w("1.0000005")),
            Ok(())
        );
        assert_eq!(
            check_value("robot_state/arm-1", &with_w("0.9999995")),
            Ok(())
        );
        // outside it, on both sides
        for bad in ["1.000002", "0.999998", "0", "-0.5", "1e200"] {
            let why = check_value("robot_state/arm-1", &with_w(bad)).unwrap_err();
            assert!(why.contains("not 1"), "{bad}: {why}");
        }
        // a negative unit quaternion is as good as its opposite
        assert_eq!(check_value("robot_state/arm-1", &with_w("-1")), Ok(()));
        // a part that is not a number is the schema's to refuse
        assert!(check_value("robot_state/arm-1", &with_w("\"1\"")).is_err());
        assert!(check_value("robot_state/arm-1", &with_w("null")).is_err());
    }

    #[test]
    fn a_robot_state_with_odd_numbers_or_json_is_refused() {
        for text in ["NaN", "Infinity", "-Infinity", "1e999"] {
            assert!(
                check_value("robot_state/arm-1", &VALID.replace("80", text)).is_err(),
                "{text}"
            );
        }
        // the battery limits are inclusive
        assert_eq!(
            check_value("robot_state/arm-1", &VALID.replace("80", "0")),
            Ok(())
        );
        assert_eq!(
            check_value("robot_state/arm-1", &VALID.replace("80", "100")),
            Ok(())
        );
        for bad in ["100.0000001", "-0.0000001", "true", "null", "\"80\""] {
            let why = check_value("robot_state/arm-1", &VALID.replace("80", bad)).unwrap_err();
            assert!(why.contains("battery_percent"), "{bad}: {why}");
        }
        for text in ["true", "5", "null", "\"x\"", "{}"] {
            assert!(check_value("robot_state/arm-1", text).is_err(), "{text}");
        }
        assert!(check_value("robot_state/arm-1", &VALID.replace("\"arm-1\"", "1")).is_err());
    }
}
