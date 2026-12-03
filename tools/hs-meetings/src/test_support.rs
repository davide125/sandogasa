// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A mock meetbot for the commands' tests.

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A meetbot search result for the SIG's meeting starting at `at`
/// (`YYYY-MM-DDTHH:MM`), recorded under `topic`.
pub fn found(at: &str, topic: &str) -> serde_json::Value {
    let (day, time) = at.split_once('T').unwrap();
    let base = format!(
        "https://meetbot-raw.fedoraproject.org/meeting_matrix_fedoraproject-org/{day}/{topic}.{day}-{}",
        time.replace(':', ".")
    );
    serde_json::json!({
        "channel": "meeting_matrix_fedoraproject-org",
        "datetime": format!("{at}:00"),
        "topic": topic,
        "url": { "logs": format!("{base}.log.html"), "summary": format!("{base}.html") }
    })
}

/// A meetbot whose search answers `results`, and the runtime serving
/// it; `status` other than 200 makes the search fail.
pub fn meetbot(status: u16, results: serde_json::Value) -> (tokio::runtime::Runtime, MockServer) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime.block_on(MockServer::start());
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/fragedpt/"))
            .respond_with(ResponseTemplate::new(status).set_body_json(results))
            .mount(&server),
    );
    (runtime, server)
}

/// Serve `body` for GET or HEAD of `at` on `server`, with its length.
pub fn serve(runtime: &tokio::runtime::Runtime, server: &MockServer, at: &str, body: &str) {
    runtime.block_on(
        Mock::given(path(at.to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(server),
    );
}
