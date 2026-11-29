const $ = id => document.getElementById(id);
const capability = location.hash.slice(1);
history.replaceState(null, "", location.pathname);
const CHAIN = "0x164ce";
const providers = [], seen = new WeakSet();
let selected, account, chain, request, epoch = 0, busy = false, consumed = false, stopped = false;
const message = text => { $("result").textContent = text; };
const names = { idle: "발급 도구의 요청을 기다리고 있습니다.", preparing: "거래와 수수료를 확인하고 있습니다.",
  review_ready: "거래를 확인하고 지갑에서 검토할 수 있습니다.", claiming: "예약 nonce를 다시 확인하고 있습니다.", awaiting_wallet: "지갑의 최종 승인을 기다리고 있습니다.",
  verifying: "반환된 거래가 요청 내용과 같은지 확인하고 있습니다.", submitted: "거래 전송을 확인했습니다. 블록 확정은 발급 도구에서 확인합니다.",
  unknown: "결과 확인이 필요합니다. 같은 요청을 다시 보내지 마세요." };
function invalidate() { epoch++; $("review").checked = false; updateButtons(); }
function addProvider(provider, label) {
  if (!provider || typeof provider.request !== "function" || seen.has(provider)) return;
  seen.add(provider);
  const item = { provider, label: String(label).slice(0, 100), id: String(providers.length) };
  providers.push(item);
  const option = document.createElement("option"); option.value = item.id; option.textContent = item.label;
  if (providers.length === 1) $("provider").replaceChildren();
  $("provider").append(option);
  if (!selected) selectProvider(item.id);
}
function selectProvider(id) {
  if (busy || consumed) return;
  const item = providers.find(p => p.id === id);
  if (!item) return;
  selected = item; account = undefined; chain = undefined; invalidate();
  item.provider.on?.("accountsChanged", () => { if (selected === item) { account = undefined; invalidate(); void refresh().catch(() => {}); } });
  item.provider.on?.("chainChanged", () => { if (selected === item) { chain = undefined; invalidate(); void refresh().catch(() => {}); } });
  $("connection").textContent = `${item.label} · 연결 버튼을 눌러 계정을 확인하세요.`;
}
function updateButtons() {
  const matches = request && account?.toLowerCase() === request.attester && chain === CHAIN;
  const ready = request?.status === "review_ready" && Date.now() < request.reviewDeadlineMs;
  $("connect").disabled = busy || consumed || !selected;
  $("provider").disabled = busy || consumed;
  $("switch").disabled = busy || consumed || !selected || !account || chain === CHAIN;
  $("review").disabled = !matches || !ready || busy || consumed;
  $("approve").disabled = !matches || !ready || !$("review").checked || busy || consumed;
}
async function api(path, body = {}) {
  const response = await fetch(path, { method: "POST", credentials: "omit", redirect: "error",
    headers: { "Content-Type": "application/json", "X-Kkori-Token": capability }, body: JSON.stringify(body) });
  const result = await response.json();
  if (!response.ok) throw Object.assign(new Error(result.error ?? result.reason ?? "local_bridge_error"), { result });
  return result;
}
async function refresh() {
  const item = selected;
  if (!item) throw new Error("지갑을 선택하세요.");
  const [accounts, chainId] = await Promise.all([
    item.provider.request({ method: "eth_accounts" }), item.provider.request({ method: "eth_chainId" }),
  ]);
  if (selected !== item) throw new Error("선택한 지갑이 변경되었습니다.");
  const nextAccount = Array.isArray(accounts) && typeof accounts[0] === "string" ? accounts[0] : undefined;
  const nextChain = typeof chainId === "string" ? chainId.toLowerCase() : undefined;
  if (account !== nextAccount || chain !== nextChain) { account = nextAccount; chain = nextChain; invalidate(); }
  $("connection").textContent = `${item.label} · ${account ?? "연결된 계정 없음"} · ${chain === CHAIN ? "GIWA Sepolia (91342)" : `체인 ${chain ?? "확인 불가"}`}`;
  updateButtons(); return { account, chain };
}
function render(value) {
  if (request?.requestId !== value.requestId) invalidate();
  request = value;
  $("state").textContent = names[value.status] ?? "확인 중입니다.";
  if (value.transaction) {
    const fields = [
      ["작업", value.operation === "register" ? "EAS 인증서 스키마 등록" : "꼬리 인증서 발급"],
      ["체인", "GIWA Sepolia · 91342"], ["발행 계정", value.attester], ["대상 계약", value.transaction.to],
      ["ETH 전송액", "0 ETH (네트워크 수수료 별도)"], ["예약 nonce", String(BigInt(value.transaction.nonce))],
      ["스키마 UID", value.schemaUid], ["예상 가스 사용량", `${BigInt(value.gasEstimate)} gas · 금액은 지갑에서 확인`],
      ["이 요청의 검토 기한", new Date(value.reviewDeadlineMs).toLocaleString("ko-KR")],
    ];
    if (value.certificate) {
      const c = value.certificate;
      fields.push(["대상 토큰", c.token], ["분석 범위 해시", c.scopeHash], ["인증서 순번", c.sequence],
        ["분석 정책", c.policyVersion],
        ["관측 종료", new Date(c.windowEnd * 1000).toLocaleString("ko-KR")],
        ["인증서 만료", new Date(value.expirationTimeSec * 1000).toLocaleString("ko-KR")],
        ["현재 분석 결과", c.currentRisk], ["평가 횟수", `전체 ${c.expectedCount} · 통과 ${c.passCount} · 경고 ${c.warnCount} · 평가불가 ${c.unknownCount}`],
        ["근거 해시", c.evidenceHash]);
    }
    $("details").replaceChildren();
    for (const [label, text] of fields) { const dt = document.createElement("dt"), dd = document.createElement("dd"); dt.textContent = label; dd.textContent = text; $("details").append(dt, dd); }
    $("transaction").textContent = JSON.stringify(value.transaction, null, 2);
  }
  if (["submitted", "unknown"].includes(value.status)) {
    consumed = true;
    message(`${names[value.status]}${value.transactionHash ? `\n거래 해시: ${value.transactionHash}` : ""}`);
  }
  updateButtons();
}
$("provider").addEventListener("change", () => selectProvider($("provider").value));
$("review").addEventListener("change", updateButtons);
$("connect").addEventListener("click", async () => {
  if (busy || consumed || !selected) return;
  const item = selected; busy = true; invalidate();
  try { await item.provider.request({ method: "eth_requestAccounts" }); await refresh(); }
  catch { message("지갑 연결을 완료하지 못했습니다. 선택한 지갑과 계정을 확인하세요."); }
  finally { busy = false; updateButtons(); }
});
$("switch").addEventListener("click", async () => {
  if (busy || consumed || !selected) return;
  busy = true; invalidate();
  try { await selected.provider.request({ method: "wallet_switchEthereumChain", params: [{ chainId: CHAIN }] }); await refresh(); }
  catch { message("체인을 전환하지 못했습니다. 지갑에서 공식 GIWA Sepolia 네트워크를 확인한 뒤 다시 연결하세요. 이 페이지는 네트워크를 자동 등록하지 않습니다."); }
  finally { busy = false; updateButtons(); }
});
$("approve").addEventListener("click", async () => {
  if ($("approve").disabled || !request || !selected) return;
  const original = request, wallet = selected, approvedEpoch = epoch;
  let claimed = false, returnedHash; busy = true; updateButtons();
  try {
    await refresh();
    if (epoch !== approvedEpoch || wallet !== selected || account?.toLowerCase() !== original.attester || chain !== CHAIN
      || Date.now() >= original.reviewDeadlineMs) throw new Error("review_changed");
    claimed = true;
    const claim = await api("/claim", { requestId: original.requestId, account, chainId: chain });
    consumed = true;
    await refresh();
    if (epoch !== approvedEpoch || wallet !== selected || account?.toLowerCase() !== original.attester || chain !== CHAIN
      || Date.now() >= claim.reviewDeadlineMs || JSON.stringify(claim.transaction) !== JSON.stringify(original.transaction)) throw new Error("review_changed");
    message("선택한 지갑에서 거래 내용을 확인하고 최종 승인하세요.");
    const hash = await wallet.provider.request({ method: "eth_sendTransaction", params: [claim.transaction] });
    returnedHash = hash;
    const result = await api("/result", { requestId: original.requestId, transactionHash: hash });
    render(result);
  } catch (error) {
    if (claimed) {
      // Reporting a failure never authorizes a second wallet invocation.
      try { render(await api("/result", { requestId: original.requestId, error: "wallet_rejected_or_interrupted" })); } catch { /* Reconcile from the durable server journal. */ }
      consumed = true;
      const knownHash = error.result?.transactionHash ?? returnedHash;
      message(`지갑 요청 결과를 확인해야 합니다. 같은 거래를 다시 보내지 마세요.${typeof knownHash === "string" ? `\n거래 해시: ${knownHash}` : ""}`);
    } else { $("review").checked = false; message("계정·체인·검토 기한 또는 요청이 변경되었습니다. 내용을 다시 확인하세요."); }
  } finally { busy = false; updateButtons(); }
});
window.addEventListener("eip6963:announceProvider", event => addProvider(event.detail?.provider, event.detail?.info?.name ?? "지갑"));
window.dispatchEvent(new Event("eip6963:requestProvider"));
for (const p of Array.isArray(window.ethereum?.providers) ? window.ethereum.providers : []) addProvider(p, p.isMetaMask ? "MetaMask" : "주입된 지갑");
addProvider(window.ethereum, window.ethereum?.isMetaMask ? "MetaMask" : "주입된 지갑");
window.addEventListener("pagehide", () => { stopped = true; invalidate(); });
async function poll() {
  if (stopped) return;
  try { render(await api("/status")); }
  catch { message("로컬 연결을 확인할 수 없습니다. 열린 요청은 재전송하지 말고 발급 도구에서 상태를 확인하세요."); }
  if (!stopped) setTimeout(poll, 1500);
}
if (/^[0-9a-f]{64}$/.test(capability)) void poll();
else { stopped = true; message("유효한 로컬 승인 링크가 필요합니다. 발급 도구가 표시한 링크를 사용하세요."); }
updateButtons();
