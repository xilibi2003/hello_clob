use std::collections::{BTreeMap, HashMap, VecDeque};
use std::cmp::Reverse;

use crate::types::*;

// ─────────────────────────────────────────────────────────────
//  核心数据结构
//
//  bids: BTreeMap<Reverse<Price>, VecDeque<Order>>
//    └─ Reverse 让 BTreeMap 按价格从高到低排序（最优买价在 .iter().next()）
//
//  asks: BTreeMap<Price, VecDeque<Order>>
//    └─ 正序，最低卖价在 .iter().next()
//
//  index: HashMap<OrderId, (Side, Price)>
//    └─ 用于 O(1) 定位订单，配合懒删除实现 O(1) cancel
// ─────────────────────────────────────────────────────────────
pub struct OrderBook {
    bids:       BTreeMap<Reverse<Price>, VecDeque<Order>>,
    asks:       BTreeMap<Price,          VecDeque<Order>>,
    index:      HashMap<OrderId, (Side, Price)>,
    id_counter: OrderId,
}

impl OrderBook {
    pub fn new() -> Self {
        Self {
            bids:       BTreeMap::new(),
            asks:       BTreeMap::new(),
            index:      HashMap::new(),
            id_counter: 1,
        }
    }

    fn alloc_id(&mut self) -> OrderId {
        let id = self.id_counter;
        self.id_counter += 1;
        id
    }

    // ── 下单入口 ──────────────────────────────────────────────

    pub fn place(&mut self, req: &PlaceOrderRequest) -> (OrderId, Vec<Trade>) {
        let id = self.alloc_id();

        // 市价单用极端价格，保证能吃掉所有对手方挂单
        let price = match req.order_type {
            OrderType::Market => match req.side {
                Side::Buy  => Price::MAX,  // 愿意以任何价格买
                Side::Sell => 0,           // 愿意以任何价格卖
            },
            OrderType::Limit => req.price.expect("limit orders require a price"),
        };

        let mut order = Order {
            id,
            side:       req.side.clone(),
            order_type: req.order_type.clone(),
            price,
            qty: req.qty,
            cancelled: false,
        };

        let trades = match order.side {
            Side::Buy  => self.match_buy(&mut order),
            Side::Sell => self.match_sell(&mut order),
        };

        // 限价单剩余部分挂单；市价单剩余直接丢弃
        if order.qty > 0 && matches!(order.order_type, OrderType::Limit) {
            self.index.insert(id, (order.side.clone(), order.price));
            match order.side {
                Side::Buy  => self.bids.entry(Reverse(order.price)).or_default().push_back(order),
                Side::Sell => self.asks.entry(order.price).or_default().push_back(order),
            }
        }

        (id, trades)
    }

    // ── 撮合算法 ──────────────────────────────────────────────
    //
    //  价格优先：只要对手方价格满足条件就撮合
    //  时间优先：同价位按 VecDeque 的 FIFO 顺序
    //
    //  每次循环取对手方最优价格档位的队首订单进行撮合，
    //  直到 incoming 数量耗尽或无法继续撮合为止。

    fn match_buy(&mut self, incoming: &mut Order) -> Vec<Trade> {
        let mut trades = vec![];

        while incoming.qty > 0 {
            // 取最低卖价
            let Some((&best_ask, _)) = self.asks.iter().next() else { break };
            // 价格不满足，停止撮合
            if best_ask > incoming.price { break }

            let queue = self.asks.get_mut(&best_ask).unwrap();

            // 懒删除：跳过已被 cancel 标记的订单
            while queue.front().map_or(false, |o| o.cancelled) {
                queue.pop_front();
            }

            let Some(resting) = queue.front_mut() else {
                self.asks.remove(&best_ask);
                continue;
            };

            let filled = incoming.qty.min(resting.qty);
            trades.push(Trade {
                price:           best_ask,
                qty:             filled,
                buyer_order_id:  incoming.id,
                seller_order_id: resting.id,
            });
            incoming.qty -= filled;
            resting.qty  -= filled;

            if resting.qty == 0 {
                let done_id = resting.id;
                queue.pop_front();
                self.index.remove(&done_id);
                if queue.is_empty() { self.asks.remove(&best_ask); }
            }
        }

        trades
    }

    fn match_sell(&mut self, incoming: &mut Order) -> Vec<Trade> {
        let mut trades = vec![];

        while incoming.qty > 0 {
            // 取最高买价
            let Some((&Reverse(best_bid), _)) = self.bids.iter().next() else { break };
            if best_bid < incoming.price { break }

            let queue = self.bids.get_mut(&Reverse(best_bid)).unwrap();

            while queue.front().map_or(false, |o| o.cancelled) {
                queue.pop_front();
            }

            let Some(resting) = queue.front_mut() else {
                self.bids.remove(&Reverse(best_bid));
                continue;
            };

            let filled = incoming.qty.min(resting.qty);
            trades.push(Trade {
                price:           best_bid,
                qty:             filled,
                buyer_order_id:  resting.id,
                seller_order_id: incoming.id,
            });
            incoming.qty -= filled;
            resting.qty  -= filled;

            if resting.qty == 0 {
                let done_id = resting.id;
                queue.pop_front();
                self.index.remove(&done_id);
                if queue.is_empty() { self.bids.remove(&Reverse(best_bid)); }
            }
        }

        trades
    }

    // ── 取消订单（懒删除）────────────────────────────────────
    //
    //  只在 index 中移除，并给队列中的订单打上 cancelled 标记。
    //  不立即从 VecDeque 中删除，避免 O(N) 的中间删除代价。
    //  实际清理在下次撮合经过该价位时顺手完成。
    //
    //  Trade-off：已取消的订单会短暂占用内存。
    //  生产环境通常用 intrusive linked list 实现真正 O(1) 删除。

    pub fn cancel(&mut self, id: OrderId) -> bool {
        let Some((side, price)) = self.index.remove(&id) else { return false };

        let queue = match side {
            Side::Buy  => self.bids.get_mut(&Reverse(price)),
            Side::Sell => self.asks.get_mut(&price),
        };

        if let Some(q) = queue {
            if let Some(o) = q.iter_mut().find(|o| o.id == id) {
                o.cancelled = true;
                return true;
            }
        }
        false
    }

    // ── 快照（供 API / WebSocket 推送）───────────────────────

    pub fn snapshot(&self) -> BookSnapshot {
        let bids = self.bids.iter()
            .filter_map(|(&Reverse(p), q)| {
                let qty: u64 = q.iter().filter(|o| !o.cancelled).map(|o| o.qty).sum();
                (qty > 0).then_some([p, qty])
            })
            .take(10)
            .collect();

        let asks = self.asks.iter()
            .filter_map(|(&p, q)| {
                let qty: u64 = q.iter().filter(|o| !o.cancelled).map(|o| o.qty).sum();
                (qty > 0).then_some([p, qty])
            })
            .take(10)
            .collect();

        BookSnapshot { bids, asks }
    }
}
