use rl_platform_overlay::network::start_network_task_with_addr;
use rl_platform_overlay::session::{MatchResult, SessionMode};
use rl_platform_overlay::state::AppState;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

async fn send_and_wait(socket: &mut TcpStream, payload: &str, observed: impl Fn() -> bool) {
    socket.write_all(payload.as_bytes()).await.unwrap();
    socket.write_all(b"\n").await.unwrap();
    while !observed() {
        sleep(Duration::from_millis(10)).await;
    }
}

async fn run_match(listener: TcpListener, state: &AppState) {
    // Consume the complete upgrade request before closing the probe. Unread
    // request bytes can cause a reset instead of the expected HTTP parse error.
    let (probe, _) = listener.accept().await.unwrap();
    let mut probe = BufReader::new(probe);
    let mut line = String::new();
    loop {
        line.clear();
        assert_ne!(
            probe.read_line(&mut line).await.unwrap(),
            0,
            "Incomplete WebSocket probe"
        );
        if line == "\r\n" {
            break;
        }
    }
    probe.write_all(b"invalid HTTP version\n").await.unwrap();
    probe.shutdown().await.unwrap();

    // Keep the TCP connection open until LobbyEntered itself clears the roster.
    let (mut socket, _) = listener.accept().await.unwrap();
    let update_state_match_start = r#"{"Event": "UpdateState", "Data": {"MatchGuid": "guid123", "Game": {"client": "TestLocalPlayer", "Arena": "Stadium_P"}, "players": [{"name": "TestLocalPlayer", "primaryId": "Steam|123456789|0", "isLocalPlayer": true, "team": 0, "boost": 82, "score": 0, "goals": 0, "saves": 0, "demos": 0}, {"name": "OpponentPlayer", "primaryId": "Steam|987654321|0", "isLocalPlayer": false, "team": 1, "boost": 45, "score": 0, "goals": 0, "saves": 0, "demos": 0}]}}"#;
    send_and_wait(&mut socket, update_state_match_start, || {
        let session = state.game.session.load();
        session.active_match_id == "guid123"
            && session.active_mode == SessionMode::Ones
            && session.local_team == Some(0)
            && !state.game.players.load().is_empty()
    })
    .await;

    send_and_wait(&mut socket, r#"{"Event": "RoundStarted"}"#, || {
        state.game.session.load().round_started
    })
    .await;

    let update_state_mid_match = r#"{"Event": "UpdateState", "Data": {"MatchGuid": "guid123", "Game": {"client": "TestLocalPlayer", "Arena": "Stadium_P", "Teams": [{"TeamNum": 0, "Score": 2}, {"TeamNum": 1, "Score": 1}]}, "players": [{"name": "TestLocalPlayer", "primaryId": "Steam|123456789|0", "isLocalPlayer": true, "team": 0, "boost": 100, "score": 150, "goals": 2, "saves": 0, "demos": 0}, {"name": "OpponentPlayer", "primaryId": "Steam|987654321|0", "isLocalPlayer": false, "team": 1, "boost": 45, "score": 80, "goals": 1, "saves": 1, "demos": 0}]}}"#;
    send_and_wait(&mut socket, update_state_mid_match, || {
        let session = state.game.session.load();
        session.blue_score == 2 && session.orange_score == 1
    })
    .await;

    let match_ended_payload =
        r#"{"Event": "MatchEnded", "Data": {"MatchGuid": "guid123", "WinnerTeamNum": 0}}"#;
    send_and_wait(&mut socket, match_ended_payload, || {
        let session = state.game.session.load();
        session.wins == 1 && session.matches_played == 1 && session.last_result == MatchResult::Win
    })
    .await;

    send_and_wait(&mut socket, r#"{"Event": "LobbyEntered"}"#, || {
        state.system.network_diagnostics.load().last_event == "LobbyEntered"
            && state.game.players.load().is_empty()
            && state.game.local_player_name.load().is_empty()
    })
    .await;
}

#[tokio::test]
async fn test_stats_api_integration() {
    let listener = match TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("Skipping stats API integration test: loopback TCP bind is not permitted");
            return;
        }
        Err(error) => panic!("Failed to bind mock Stats API server: {error}"),
    };
    let addr = listener.local_addr().unwrap().to_string();
    let state = AppState::new_with_debug(true);
    let client = start_network_task_with_addr(state.clone(), &addr);
    tokio::select! {
        _ = client => panic!("Stats API client stopped unexpectedly"),
        result = timeout(Duration::from_secs(5), run_match(listener, &state)) => {
            if result.is_err() {
                let diagnostics = state.system.network_diagnostics.load();
                panic!(
                    "Stats API timeout. Transport {:?}, last event {:?}, connection error {:?}, parse error {:?}",
                    diagnostics.transport, diagnostics.last_event,
                    diagnostics.last_connection_error, diagnostics.last_parse_error
                );
            }
        }
    }
}
