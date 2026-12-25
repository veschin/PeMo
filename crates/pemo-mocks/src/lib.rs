pub mod confluence;
pub mod findings;
pub mod fixtures;
pub mod gitlab;
pub mod gitlab_mut;
pub mod http;
pub mod jira;
pub mod llm;
pub mod rag;
pub mod routes;
pub mod state;
pub mod util;

pub use http::{serve_forever, MockServer, Request, Response};
pub use routes::MOCK_HOSTS;
pub use state::MockState;

pub const DEFAULT_FIXTURE_TOKEN: &str = "pemo-fixture-token";
