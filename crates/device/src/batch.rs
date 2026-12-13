//! Recognize old submissions without ever sending them to a model.
pub const SALES_REQUEST: &str = "sales:";
pub const RETIRED: &str = "This review was saved. The lead demo has been retired.";

pub fn retired(prompt: &str) -> bool {
    prompt.split_whitespace().next() == Some("/qualify")
}
