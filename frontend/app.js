const API = 'http://localhost:3000';
const WS_URL = 'ws://localhost:3000/ws';
const PRICE_SCALE = 100;
const QTY_SCALE = 1000;

// ── 状态 ──────────────────────────────────────────────────────
let selectedSide = 'buy';
let selectedType = 'limit';
let ws = null;

// ── WebSocket ─────────────────────────────────────────────────

function connect() {
  ws = new WebSocket(WS_URL);

  ws.onopen = () => setStatus(true);

  ws.onmessage = ({ data }) => {
    const msg = JSON.parse(data);
    updateOrderBook(msg.book);
    if (msg.trades.length > 0) prependTrades(msg.trades);
  };

  ws.onclose = () => {
    setStatus(false);
    // 3 秒后重连
    setTimeout(connect, 3000);
  };

  ws.onerror = () => ws.close();
}

function setStatus(connected) {
  const el = document.getElementById('conn-status');
  el.textContent = connected ? '已连接' : '未连接';
  el.className   = 'status ' + (connected ? 'connected' : 'disconnected');
}

// ── 渲染订单簿 ────────────────────────────────────────────────
//
//  展示方式（标准 Level 2 视图）：
//    Asks 倒序展示（最差卖价在上，最优卖价靠近分割线）
//    Bids 正序展示（最优买价靠近分割线）
//
//  这样 spread 两侧就是最优买卖价，符合真实交易界面习惯。

function updateOrderBook(book) {
  // Asks：snapshot 是低→高，需要倒转使最低（最优）卖价靠近中线
  const asksHtml = [
    '<tr class="book-title ask-section"><td colspan="2">卖单列表</td></tr>',
    '<tr class="book-subhead"><th>价格（USDT）</th><th>数量（ETH）</th></tr>',
    ...[...book.asks].reverse().map(([price, qty]) =>
      `<tr class="ask"><td>${formatPrice(price)}</td><td>${formatQty(qty)}</td></tr>`
    ),
  ].join('');

  // Bids：snapshot 已是高→低
  const bidsHtml = [
    '<tr class="book-title bid-section"><td colspan="2">买单列表</td></tr>',
    '<tr class="book-subhead"><th>价格（USDT）</th><th>数量（ETH）</th></tr>',
    ...book.bids.map(([price, qty]) =>
      `<tr class="bid"><td>${formatPrice(price)}</td><td>${formatQty(qty)}</td></tr>`
    ),
  ].join('');

  document.getElementById('asks-body').innerHTML = asksHtml;
  document.getElementById('bids-body').innerHTML = bidsHtml;

  // 计算并显示 spread
  const bestBid = book.bids[0]?.[0];
  const bestAsk = book.asks[0]?.[0];
  const spread  = (bestBid != null && bestAsk != null)
    ? `价差：${formatPrice(bestAsk - bestBid)}  (${formatPrice(bestBid)} / ${formatPrice(bestAsk)})`
    : '价差：—';
  document.getElementById('spread-info').textContent = spread;
}

// ── 渲染成交记录 ──────────────────────────────────────────────

function prependTrades(trades) {
  const tbody = document.getElementById('trades-body');
  const now   = new Date().toLocaleTimeString('zh-CN', { hour12: false });

  // 最新成交插入到顶部，最多保留 30 条
  const rows = trades.map(t =>
    `<tr>
      <td class="price">${formatPrice(t.price)}</td>
      <td>${formatQty(t.qty)}</td>
      <td>#${t.buyer_order_id}</td>
      <td>#${t.seller_order_id}</td>
      <td>${now}</td>
    </tr>`
  ).join('');

  tbody.insertAdjacentHTML('afterbegin', rows);

  // 裁剪超出的行
  while (tbody.rows.length > 30) tbody.deleteRow(-1);
}

// ── 下单 ──────────────────────────────────────────────────────

document.getElementById('order-form').addEventListener('submit', async (e) => {
  e.preventDefault();

  const price = document.getElementById('price-input').value;
  const qty   = parseScaledInput(document.getElementById('qty-input').value, QTY_SCALE);

  if (!qty || qty <= 0) { showHint('order-result', '请填写有效数量，最小为 0.001 ETH', false); return; }
  if (selectedType === 'limit' && (!price || parseScaledInput(price, PRICE_SCALE) <= 0)) {
    showHint('order-result', '限价单请填写有效价格，最小为 0.01 USDT', false);
    return;
  }

  const body = {
    side:       selectedSide,
    order_type: selectedType,
    qty,
    ...(selectedType === 'limit' && { price: parseScaledInput(price, PRICE_SCALE) }),
  };

  try {
    const res  = await fetch(`${API}/api/order`, {
      method:  'POST',
      headers: { 'Content-Type': 'application/json' },
      body:    JSON.stringify(body),
    });
    const data = await res.json();
    if (!res.ok) {
      showHint('order-result', data.error || '下单失败', false);
      return;
    }

    const tradeInfo = data.trades.length > 0
      ? `，成交 ${data.trades.length} 笔`
      : '，已挂单';
    showHint('order-result', `订单 #${data.order_id} 成功${tradeInfo}`, true);

    // 方便测试撤单：把订单 ID 填入撤单框
    document.getElementById('cancel-id').value = data.order_id;
  } catch {
    showHint('order-result', '请求失败，请检查后端是否运行', false);
  }
});

// ── 撤单 ──────────────────────────────────────────────────────

document.getElementById('cancel-btn').addEventListener('click', async () => {
  const id = parseInt(document.getElementById('cancel-id').value, 10);
  if (!id) { showHint('cancel-result', '请填写订单 ID', false); return; }

  try {
    const res  = await fetch(`${API}/api/order/${id}`, { method: 'DELETE' });
    const data = await res.json();
    showHint('cancel-result', data.ok ? `#${id} 已撤销` : `#${id} 不存在或已成交`, data.ok);
  } catch {
    showHint('cancel-result', '请求失败', false);
  }
});

// ── Toggle 按钮 ───────────────────────────────────────────────

document.getElementById('side-toggle').addEventListener('click', (e) => {
  const btn = e.target.closest('button[data-value]');
  if (!btn) return;
  selectedSide = btn.dataset.value;
  setActive('side-toggle', btn);
  updateSubmitBtn();
});

document.getElementById('type-toggle').addEventListener('click', (e) => {
  const btn = e.target.closest('button[data-value]');
  if (!btn) return;
  selectedType = btn.dataset.value;
  setActive('type-toggle', btn);
  updatePriceFieldVisibility();
});

function setActive(groupId, activeBtn) {
  document.getElementById(groupId).querySelectorAll('button').forEach(b => {
    b.classList.toggle('active', b === activeBtn);
  });
}

function updateSubmitBtn() {
  const btn = document.getElementById('submit-btn');
  if (selectedSide === 'buy') {
    btn.textContent = '提交买单';
    btn.className   = 'btn-buy';
  } else {
    btn.textContent = '提交卖单';
    btn.className   = 'btn-sell';
  }
}

function updatePriceFieldVisibility() {
  const priceField = document.getElementById('price-field');
  const priceInput = document.getElementById('price-input');
  const isMarket = selectedType === 'market';

  priceField.classList.toggle('hidden', isMarket);
  priceInput.disabled = isMarket;

  if (isMarket) {
    priceInput.value = '';
  }
}

function parseScaledInput(value, scale) {
  const number = Number.parseFloat(value);
  if (!Number.isFinite(number) || number <= 0) {
    return 0;
  }

  return Math.round(number * scale);
}

function formatPrice(value) {
  return (value / PRICE_SCALE).toFixed(2);
}

function formatQty(value) {
  return (value / QTY_SCALE).toFixed(3);
}

// ── 工具 ──────────────────────────────────────────────────────

function showHint(id, msg, ok) {
  const el = document.getElementById(id);
  el.textContent = msg;
  el.className   = 'hint ' + (ok ? 'ok' : 'err');
}

// ── 初始化 ────────────────────────────────────────────────────
updatePriceFieldVisibility();
connect();
