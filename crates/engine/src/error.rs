use std::fmt;

/// A bundle whose pipelines cannot be compiled; lists every problem.
#[derive(Debug, thiserror::Error)]
pub struct CompileError {
    pub problems: Vec<String>,
    /// The problems of step pipelines, with code and position (also in
    /// `problems`).
    pub diagnostics: Vec<decyra_model::Diagnostic>,
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "pipelines cannot be compiled ({} problems):",
            self.problems.len()
        )?;
        for problem in &self.problems {
            writeln!(f, "  {problem}")?;
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    #[error("node '{node}' failed: {message}")]
    Node { node: String, message: String },
    #[error("deadline exceeded")]
    Timeout,
}
