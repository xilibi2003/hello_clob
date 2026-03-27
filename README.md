# CLOB Demo

一个中央限价订单簿（Central Limit Order Book）Demo，展示撮合引擎、请求串行化和实时行情广播的核心实现方式。

## 项目结构

```
hello_clob/
├── backend/        # Rust 撮合引擎 + HTTP/WebSocket API
│   └── src/
│       ├── types.rs       # 数据类型定义
│       ├── order_book.rs  # 撮合引擎核心
│       └── main.rs        # Axum 服务入口
└── frontend/       # 原生 HTML/CSS/JS 前端
    ├── index.html
    ├── style.css
    └── app.js
```

## 快速启动

**后端**（端口 3000）：

```bash
cd backend
cargo run
```

**前端**：

```bash
open frontend/index.html
```

## 核心设计

### 1. 单线程撮合 Actor

后端不是让多个 HTTP 请求直接并发访问 `OrderBook`，而是启动一个单独的撮合 actor 持有唯一账本实例。外部请求通过有界队列发送命令：

- `Place`：下单
- `Cancel`：撤单
- `Snapshot`：获取快照

这样所有订单请求都会按进入队列的顺序串行执行，避免共享锁下的状态竞争，也更接近真实撮合引擎的事件循环模型。

### 2. 订单簿排序

用 `BTreeMap<Reverse<Price>, VecDeque<Order>>` 表示买单，`Reverse` 让价格自动从高到低排列；卖单用正序 `BTreeMap<Price, VecDeque<Order>>`。每个价格档位是一个 FIFO 队列，保证时间优先。

### 3. 撮合算法（价格-时间优先）

每次取对手方最优价格档位的队首订单进行撮合，直到 incoming 数量耗尽或价格不满足为止。部分成交后剩余数量继续挂单（限价单）或直接丢弃（市价单）。

### 4. 原子一致的响应与广播

下单和撤单都在 actor 内完成状态修改，并基于同一个最新状态生成：

- HTTP 响应
- WebSocket `update` 消息
- 订单簿快照

因此返回给客户端的成交结果和广播出去的 `book` 来自同一次状态变更，不会再出现“响应是旧状态、广播是新状态”的不一致问题。

### 5. 取消订单（懒删除）

取消时只在索引中移除并打上 `cancelled` 标记，不立即从 `VecDeque` 中删除（避免 O(N) 中间删除）。实际清理在下次撮合经过该价位时顺手完成。生产环境通常用 intrusive linked list 实现真正 O(1) 删除。

注意：当前实现是“快速定位价位 + 价位队列内线性查找目标订单”，因此更准确地说，撤单不是严格的全局 `O(1)`。

### 6. 输入校验

后端会拒绝非法订单请求，例如：

- `qty <= 0`
- 限价单缺少价格
- 限价单价格小于等于 0

## API

| 方法     | 路径             | 说明                             |
| -------- | ---------------- | -------------------------------- |
| `POST`   | `/api/order`     | 下单，成功时返回订单号和成交列表 |
| `DELETE` | `/api/order/:id` | 撤单                             |
| `GET`    | `/api/orderbook` | 获取当前深度快照                 |
| `WS`     | `/ws`            | 实时推送初始快照和后续订单簿变更 |

**下单请求示例：**

```json
{ "side": "buy", "order_type": "limit", "price": 100, "qty": 10 }
{ "side": "sell", "order_type": "market", "qty": 5 }
```

**下单成功响应示例：**

```json
{
  "order_id": 12,
  "trades": [
    { "price": 100, "qty": 5, "buyer_order_id": 12, "seller_order_id": 7 }
  ]
}
```

**下单失败响应示例：**

```json
{ "error": "limit orders require a positive price" }
```

**WebSocket 消息示例：**

首次连接会收到：

```json
{
  "type": "init",
  "trades": [],
  "book": {
    "bids": [[100, 8]],
    "asks": [[101, 3]]
  }
}
```

后续状态更新会收到：

```json
{
  "type": "update",
  "trades": [
    { "price": 101, "qty": 2, "buyer_order_id": 13, "seller_order_id": 9 }
  ],
  "book": {
    "bids": [[100, 8]],
    "asks": [[101, 1]]
  }
}
```
