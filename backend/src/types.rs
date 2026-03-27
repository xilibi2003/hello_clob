use serde::{Deserialize, Serialize};

// 用整数表示价格和数量，避免浮点精度问题。
// 当前前端按不同精度缩放：
// 例如：price = 200000 表示 2000.00 USDT / ETH
//      qty   = 1250   表示 1.250 ETH
pub type Price   = u64;
pub type Qty     = u64;
pub type OrderId = u64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side { Buy, Sell }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrderType { Limit, Market }

// 内部订单结构，不对外暴露
#[derive(Debug, Clone)]
pub struct Order {
    pub id:         OrderId,
    pub side:       Side,
    pub order_type: OrderType,
    pub price:      Price,    // 市价单此字段无意义
    pub qty:        Qty,
    pub cancelled:  bool,     // 懒删除标记
}

#[derive(Debug, Clone, Serialize)]
pub struct Trade {
    pub price:            Price,
    pub qty:              Qty,
    pub buyer_order_id:   OrderId,
    pub seller_order_id:  OrderId,
}

// ── API 请求 / 响应 ──────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct PlaceOrderRequest {
    pub side:       Side,
    pub order_type: OrderType,
    pub price:      Option<Price>,  // market 单不需要填
    pub qty:        Qty,
}

#[derive(Serialize)]
pub struct PlaceOrderResponse {
    pub order_id: OrderId,
    pub trades:   Vec<Trade>,
}

// ── WebSocket 推送 ───────────────────────────────────────────

/// 订单簿快照，每个元素 [price, qty]
#[derive(Clone, Serialize)]
pub struct BookSnapshot {
    pub bids: Vec<[u64; 2]>,  // 按价格从高到低
    pub asks: Vec<[u64; 2]>,  // 按价格从低到高
}

#[derive(Clone, Serialize)]
pub struct WsMessage {
    #[serde(rename = "type")]
    pub msg_type: &'static str,
    pub trades:   Vec<Trade>,
    pub book:     BookSnapshot,
}
