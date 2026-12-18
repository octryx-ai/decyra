//! Why a call failed: the code goes to the metrics, the text to the step.
//! A server error names its SQLSTATE and the class it belongs to only,
//! because the server's message may quote parameter or row values.

use std::fmt::Display;

use deadpool_postgres::PoolError;

/// The SQLSTATE of a statement the server cancelled.
const CANCELED: &str = "57014";

pub(crate) struct Failure {
    pub code: String,
    pub text: String,
}

impl Failure {
    /// An error of the server or of the connection to it.
    pub fn server(error: &tokio_postgres::Error) -> Self {
        let Some(db) = error.as_db_error() else {
            return Self::other(chain(error));
        };
        let state = db.code().code();
        if state == CANCELED {
            return Self::timeout(
                "timed out: the server cancelled the statement (statement_timeout)",
            );
        }
        Self {
            code: format!("postgres_{state}"),
            text: format!("server error {state} {}", class(state)),
        }
    }

    /// No connection could be taken from the pool.
    pub fn pool(error: &PoolError) -> Self {
        match error {
            PoolError::Backend(error) => Self::server(error),
            PoolError::Timeout(_) => {
                Self::timeout("timed out waiting for a connection of the pool")
            }
            other => Self::other(other),
        }
    }

    pub fn timeout(text: &str) -> Self {
        Self {
            code: "timeout".to_owned(),
            text: text.to_owned(),
        }
    }

    /// What the block itself refuses: a value it cannot map, a parameter
    /// without a value, more rows than `limit`.
    pub fn refused(text: impl Into<String>) -> Self {
        Self {
            code: "error".to_owned(),
            text: text.into(),
        }
    }

    pub fn other(error: impl Display) -> Self {
        Self {
            code: "error".to_owned(),
            text: error.to_string(),
        }
    }
}

/// A connection error with its causes (`error performing TLS handshake:
/// invalid peer certificate: UnknownIssuer`). Only the server's own errors
/// quote values, and those are mapped to their SQLSTATE above.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        let part = next.to_string();
        if !text.ends_with(&part) {
            text.push_str(": ");
            text.push_str(&part);
        }
        cause = next.source();
    }
    text
}

/// The classes of SQLSTATE codes (their first two characters), as ISO 9075
/// names them.
const CLASSES: [(&str, &str); 43] = [
    ("00", "successful_completion"),
    ("01", "warning"),
    ("02", "no_data"),
    ("03", "sql_statement_not_yet_complete"),
    ("08", "connection_exception"),
    ("09", "triggered_action_exception"),
    ("0A", "feature_not_supported"),
    ("0B", "invalid_transaction_initiation"),
    ("0F", "locator_exception"),
    ("0L", "invalid_grantor"),
    ("0P", "invalid_role_specification"),
    ("0Z", "diagnostics_exception"),
    ("20", "case_not_found"),
    ("21", "cardinality_violation"),
    ("22", "data_exception"),
    ("23", "integrity_constraint_violation"),
    ("24", "invalid_cursor_state"),
    ("25", "invalid_transaction_state"),
    ("26", "invalid_sql_statement_name"),
    ("27", "triggered_data_change_violation"),
    ("28", "invalid_authorization_specification"),
    ("2B", "dependent_privilege_descriptors_still_exist"),
    ("2D", "invalid_transaction_termination"),
    ("2F", "sql_routine_exception"),
    ("34", "invalid_cursor_name"),
    ("38", "external_routine_exception"),
    ("39", "external_routine_invocation_exception"),
    ("3B", "savepoint_exception"),
    ("3D", "invalid_catalog_name"),
    ("3F", "invalid_schema_name"),
    ("40", "transaction_rollback"),
    ("42", "syntax_error_or_access_rule_violation"),
    ("44", "with_check_option_violation"),
    ("53", "insufficient_resources"),
    ("54", "program_limit_exceeded"),
    ("55", "object_not_in_prerequisite_state"),
    ("57", "operator_intervention"),
    ("58", "system_error"),
    ("72", "snapshot_too_old"),
    ("F0", "configuration_file_error"),
    ("HV", "foreign_data_wrapper_error"),
    ("P0", "plpgsql_error"),
    ("XX", "internal_error"),
];

/// The class a SQLSTATE belongs to.
fn class(state: &str) -> &'static str {
    let code = state.get(..2).unwrap_or_default();
    CLASSES
        .iter()
        .find(|(known, _)| *known == code)
        .map_or("unknown_class", |(_, name)| *name)
}

#[cfg(test)]
mod tests {
    use super::class;

    #[test]
    fn a_sqlstate_belongs_to_its_class() {
        assert_eq!(class("25006"), "invalid_transaction_state");
        assert_eq!(class("42P01"), "syntax_error_or_access_rule_violation");
        assert_eq!(class("57014"), "operator_intervention");
        assert_eq!(class("28P01"), "invalid_authorization_specification");
        assert_eq!(class("23505"), "integrity_constraint_violation");
        assert_eq!(class(""), "unknown_class");
        assert_eq!(class("ZZ"), "unknown_class");
    }
}
