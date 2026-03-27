mod order_book;
mod types;

use axum::{
    extract::{
        ws::{Message, WebSocket},
        Path, State, WebSocketUpgrade,
    },
    http::StatusCode,
    response::IntoResponse,
    routing::{delete, get, post},
    Json, Router,
};
use order_book::OrderBook;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, oneshot};
use tower_http::cors::CorsLayer;
use types::*;

// ── 共享状态 ──────────────────────────────────────────────────
//
//  - engine: 单线程撮合 actor，持有唯一 OrderBook 实例
//  - tx:     广播频道，actor 在状态变更后推送原子快照

struct AppState {
    engine: EngineHandle,
}

#[derive(Clone)]
struct EngineHandle {
    cmd_tx: mpsc::Sender<EngineCommand>,
    tx:     broadcast::Sender<String>,
}

enum EngineCommand {
    Place {
        req:  PlaceOrderRequest,
        resp: oneshot::Sender<PlaceOrderResponse>,
    },
    Cancel {
        id:   OrderId,
        resp: oneshot::Sender<bool>,
    },
    Snapshot {
        resp: oneshot::Sender<BookSnapshot>,
    },
}

impl EngineHandle {
    async fn place(&self, req: PlaceOrderRequest) -> PlaceOrderResponse {
        let (resp_tx, resp_rx) = oneshot::channel();
        self.cmd_tx
            .send(EngineCommand::Place { req, resp: resp_tx })
            .await
            .expect("engine task stopped");
        resp_rx.await.expect("engine task dropped place response")
    }

    async fn cancel(&self, id: OrderId) -> bool {
        let (resp_tx, resp_rx) = oneshot::channel();
        self.cmd_tx
            .send(EngineCommand::Cancel { id, resp: resp_tx })
            .await
            .expect("engine task stopped");
        resp_rx.await.expect("engine task dropped cancel response")
    }

    async fn snapshot(&self) -> BookSnapshot {
        let (resp_tx, resp_rx) = oneshot::channel();
        self.cmd_tx
            .send(EngineCommand::Snapshot { resp: resp_tx })
            .await
            .expect("engine task stopped");
        resp_rx.await.expect("engine task dropped snapshot response")
    }

    fn subscribe(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }
}

async fn run_engine(
    mut cmd_rx: mpsc::Receiver<EngineCommand>,
    tx: broadcast::Sender<String>,
) {
    let mut book = OrderBook::new();

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            EngineCommand::Place { req, resp } => {
                let (order_id, trades) = book.place(&req);
                let book_snapshot = book.snapshot();
                let response = PlaceOrderResponse {
                    order_id,
                    trades: trades.clone(),
                };
                let message = serde_json::to_string(&WsMessage {
                    msg_type: "update",
                    trades,
                    book: book_snapshot,
                })
                .expect("serialize update");

                let _ = resp.send(response);
                let _ = tx.send(message);
            }
            EngineCommand::Cancel { id, resp } => {
                let ok = book.cancel(id);
                if ok {
                    let message = serde_json::to_string(&WsMessage {
                        msg_type: "update",
                        trades: vec![],
                        book: book.snapshot(),
                    })
                    .expect("serialize update");
                    let _ = tx.send(message);
                }
                let _ = resp.send(ok);
            }
            EngineCommand::Snapshot { resp } => {
                let _ = resp.send(book.snapshot());
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>(1024);
    let (tx, _) = broadcast::channel::<String>(64);
    tokio::spawn(run_engine(cmd_rx, tx.clone()));

    let state = Arc::new(AppState {
        engine: EngineHandle { cmd_tx, tx },
    });

    let app = Router::new()
        .route("/api/order",      post(place_order))
        .route("/api/order/:id",  delete(cancel_order))
        .route("/api/orderbook",  get(get_orderbook))
        .route("/ws",             get(ws_handler))
        .layer(CorsLayer::permissive())
        .with_state(state);

    println!("Backend running → http://0.0.0.0:3000");
    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

// ── REST 处理器 ───────────────────────────────────────────────

async fn place_order(
    State(state): State<Arc<AppState>>,
    Json(req):    Json<PlaceOrderRequest>,
) -> Result<Json<PlaceOrderResponse>, (StatusCode, Json<serde_json::Value>)> {
    validate_place_order(&req)?;
    Ok(Json(state.engine.place(req).await))
}

async fn cancel_order(
    State(state): State<Arc<AppState>>,
    Path(id):     Path<u64>,
) -> Json<serde_json::Value> {
    let ok = state.engine.cancel(id).await;
    Json(serde_json::json!({ "ok": ok }))
}

async fn get_orderbook(State(state): State<Arc<AppState>>) -> Json<BookSnapshot> {
    Json(state.engine.snapshot().await)
}

fn validate_place_order(
    req: &PlaceOrderRequest,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if req.qty == 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "qty must be greater than 0" })),
        ));
    }

    if matches!(req.order_type, OrderType::Limit) && req.price.unwrap_or(0) == 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "limit orders require a positive price" })),
        ));
    }

    Ok(())
}

// ── WebSocket ─────────────────────────────────────────────────

async fn ws_handler(
    ws:              WebSocketUpgrade,
    State(state):    State<Arc<AppState>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws(socket, state))
}

async fn handle_ws(mut socket: WebSocket, state: Arc<AppState>) {
    let mut rx = state.engine.subscribe();

    // 新连接时推送当前快照
    let book = state.engine.snapshot().await;
    let init = serde_json::to_string(&WsMessage {
        msg_type: "init",
        trades:   vec![],
        book,
    })
    .unwrap();
    if socket.send(Message::Text(init)).await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            // 有新的订单簿更新，转发给客户端
            Ok(text) = rx.recv() => {
                if socket.send(Message::Text(text)).await.is_err() { break; }
            }
            // 客户端断开
            msg = socket.recv() => {
                if msg.is_none() { break; }
            }
        }
    }
}
