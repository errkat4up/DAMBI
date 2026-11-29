# 담비 SDK 꼬리 인증서 개발 계획

노션의 꼬리(kkori)는 **자산의 일정 기간 위험 분석 결과와 그 발행자·기준·관측 범위를 검증하는 EAS 증명**이다. 기존 거래 정책과 스캠 탐지기를 유지하면서, 서버의 이력 수집·집계·발급과 SDK의 증명 검증을 연결한다. 이 문서는 구현 계약과 단계 상태를 관리한다. 실행 결과는 [SDK 검증 기록](../../fixtures/sdk/README.md#kkori-인증서-v1)에 한 번 기록한다.

기준일은 2026-11-29 KST다. 요구사항은 [노션 명세](https://app.notion.com/p/node-kkori-3d94cc637d5e804cbe50db65ea8fd964), 구현 기반은 [GitHub main a6e1e80](https://github.com/errkat4up/DAMBI/tree/a6e1e807338debf25679ee1bae6617a712d9a204)다. 기존 `fix/dambi-sub-domain` 작업본의 사용자 변경을 보존하고, 최신 main 기반 `kkori-certificate` 작업본에 구현했다. 아래는 설계 계약이며 현재 지원 범위와 실행 방법은 [SDK 안내](../../packages/core/docs/kkori.md), 단계 상태는 9절에서 확인한다.

## 1. 목표와 적용 범위

첫 완성 범위는 GIWA Sepolia의 지원 DEX 한 곳·검증된 소수 풀에 대해 이력을 수집하고, 담비 기본 기준으로 분석한 꼬리를 발급하며, 외부 지갑이 SDK로 자산 상세·토큰 전송 직전에 검증할 수 있는 상태다. 기존 GIWA 단일 홉 Swap에도 대상과 풀이 일치할 때 연결한다. 노션의 전송 화면을 우선하며, 인증서로 수신자나 spender의 신뢰를 대신 판단하지 않는다.

| 포함 | 별도 후속 범위 |
| --- | --- |
| 고정 평가 시점 통계, 현재 위험, 평가불가 구분 | 자산의 투자 안전 확률이나 가격 예측 |
| 가격·유동성 탐지기 재사용, 구간별 체결 거래량 확장 | 모든 DEX·멀티홉·다른 체인으로의 일반화 |
| EAS 스키마, 발급·갱신·만료·철회·재구성 대응 | GIWA Mainnet 전환 |
| SDK 조회·검증·전용 Fact 채널·개인 정책 결합 | 공식 Dojang 등록 및 GIWA Wallet 배포 완료 선언 |
| 기본 인증과 맞춤 평가의 기준 구분 | 사용자마다 온체인 인증서를 자동 발급하는 기능 |
| Node·브라우저 소비자 예제와 서명 전 표시 | 담비 SDK가 사용자 대신 거래를 서명·전송하는 기능 |

공식 Dojang 편입과 GIWA Wallet 노출은 기술 구현과 별도로 GIWA 측 연동이 필요하다. 기존 온체인 PolicyRegistry는 **정책 배포**용이고 EAS는 **분석 결과 증명**용이다. 주소·키·버전·캐시를 섞지 않는다.

## 2. 저장소 분석과 연결 위치

| 현재 구현 | 확인된 역할·제한 | 꼬리에서 할 일 |
| --- | --- | --- |
| `packages/core/src/core.ts`, `types/plan.ts` | `check`, `plan`, 동기 `evaluate`, 일회용 plan, `discard` | 선택 설정 `kkori`, `kkoriCalls`, 전용 결과 입력 추가 |
| `runtime/core-runtime.ts`, `runtime/scam-runtime.ts` | 일반 Fact와 스캠의 별도 조회·시간 예산·취소 처리 | 꼬리 조회를 병행하되 거래 정책 평가는 계속 수행 |
| `crates/dambi-core/src/session/facts.rs` | callId·planId·시점·형식 검증. EAS 진위 검증은 없음 | 일반 Fact에 `verified:true`를 넣는 방식 대신 전용 검증 채널 사용 |
| `crates/dambi-core/src/session/scam/plan.rs` | Uniswap V2 Swap의 token_out을 대상으로 추출. Transfer는 제외 | 전송 토큰·체인과 Swap의 실제 풀을 추출하는 꼬리 대상 계획 추가 |
| `crates/scam-filter/src/{types,rules,generators,series}.rs` | 순수 R1 변화 횟수·R2 스위칭 밀도 탐지. `price/liquidity`만 지원 | 탐지기 재사용, 거래량 입력의 버전 확장, 슬롯별 집계 추가 |
| `crates/dambi-core/src/scam/window_rules.rs` | 알고리즘 입출력 변환과 작업량 제한 | 규칙 호환·자원 한도 재사용. 서버 실행에도 작업량 한도 적용 |
| `adapters/scam/scam-pool-history.ts` | getReserves + Sync로 블록별 reserve 이력 생성 | Swap 체결량 수집을 별도로 추가. Sync/Transfer를 거래량으로 사용하지 않음 |
| `adapters/scam/scam-history-store.ts` | 인스턴스 내부 bounded Map 캐시 | 영속 이력 DB·재시작 cursor는 신규 구현 |
| `adapters/scam/scam-rpc.ts` | 현재 `latest-confirmDepth`, 풀 정체성·블록 해시 검사 | 꼬리 수집기는 실제 `safe/finalized` 태그를 사용 |
| `adapters/policy/onchain-policy.ts` | PolicyRegistry의 chain·code·finality·상태 최신성 검사 | 검증 패턴 참고. EAS 전용 codec/trust는 분리 |
| `crates/dambi-core/src/session/scam/mod.rs` | 스캠 warn은 allow를 warn으로 올리고 기존 deny 보존 | 동일 원칙으로 꼬리 경고 합성 |
| `crates/policy-server/{db,server}` | PostgreSQL·HTTP 기반. 전역 DEX 이력/증명 테이블 없음 | 서버 workspace에 독립 꼬리 실행 모듈 추가 |
| `crates/policy-server/server/src/scam.rs` | 기존 `/v1/scam/pool-check`가 탐지기를 호출하지만 Ethereum V2·제한된 시간/규칙에 한정되고 인증용 근거 binding을 제공하지 않음 | HTTP/RPC 골격만 참고. 임시 block/rules hash·decimals·생성시점 가정을 꼬리 근거에 재사용하지 않음 |
| `registry-api` | 서명 정책·스캠 번들 배포 | 인증 발급 비밀키나 분석 작업자를 이 API에 혼합하지 않음 |

소스 근거: [공개 API](https://github.com/errkat4up/DAMBI/blob/a6e1e807338debf25679ee1bae6617a712d9a204/packages/core/src/core.ts), [Fact 검증](https://github.com/errkat4up/DAMBI/blob/a6e1e807338debf25679ee1bae6617a712d9a204/crates/dambi-core/src/session/facts.rs), [기존 대상 추출](https://github.com/errkat4up/DAMBI/blob/a6e1e807338debf25679ee1bae6617a712d9a204/crates/dambi-core/src/session/scam/plan.rs), [탐지기](https://github.com/errkat4up/DAMBI/tree/a6e1e807338debf25679ee1bae6617a712d9a204/crates/scam-filter/src), [이력 생성](https://github.com/errkat4up/DAMBI/blob/a6e1e807338debf25679ee1bae6617a712d9a204/packages/core/src/adapters/scam/scam-pool-history.ts).

일반 `PlannedCall.method`는 문자열이므로 기존 Fact 방식으로 새로운 RPC 호출 자체는 추가할 수 있다. 하지만 증명 상태·자산 위험·거래 정책을 분리하고 수명주기를 집행해야 하므로, 이미 존재하는 스캠의 전용 채널 패턴을 따른다. 기존 `scam` 설정과 꼬리는 독립적으로 활성화할 수 있다.

## 3. 구성과 초기 네트워크

```mermaid
flowchart LR
  RPC[GIWA Nodit RPC 또는 자체 노드] --> IDX[DEX 인덱서]
  IDX --> DB[이력과 평가 슬롯 저장소]
  DB --> ANALYSIS[기존 탐지기와 꼬리 집계]
  ANALYSIS --> EVIDENCE[불변 근거 자료]
  EVIDENCE --> ISSUER[EAS 발급 작업자]
  ISSUER --> EAS[GIWA EAS]
  EVIDENCE --> API[꼬리 조회 API]
  API --> VERIFY[SDK 꼬리 검증 어댑터]
  EAS --> VERIFY
  RPC --> VERIFY
  VERIFY --> CORE[Core 개인 정책 평가와 결과 결합]
  CORE --> UI[지갑 서명 전 표시]
```

초기 연결은 기존 비공개 설정 **`/Users/spu/.config/dambi/nodit.env`**를 사용한다. 저장소의 `git config --local --get dambi.privateRpcConfig`도 이 파일을 가리킨다. 같은 디렉터리의 안내 파일에 Nodit Business 사용 가능 및 향후 꼬리 인증서 작업 용도가 명시되어 있다. 일반 조회·polling·로그 backfill에는 `NODIT_GIWA_SEPOLIA_HTTPS_URL`, WSS 기능에는 `NODIT_GIWA_SEPOLIA_WSS_URL`을 선택하여 신뢰된 프로세스에 주입한다. 기존 배포 endpoint를 자동 변경하지 않는다. 전체 URL과 API key는 문서·소스·로그·브라우저 배포물에 저장하지 않는다. 이 파일은 RPC 접속 설정이며 인증서 서명키나 Registry 주소가 아니다. 자체 노드는 노션의 운영 목표로 유지하되 초기 SDK·분석 구현의 선행 조건으로 두지 않는다.

| 설정 | 기준 |
| --- | --- |
| 체인 | GIWA Sepolia, chain ID `91342` |
| EAS | `0x4200000000000000000000000000000000000021` |
| SchemaRegistry | `0x4200000000000000000000000000000000000020` |
| 자체 노드 전환 | 공식 `op-node + op-reth`; Full node + 이력 DB부터 시작하고 필요한 과거 상태 보존을 검증 |
| 데이터와 증명 확정성 | 관측 기준 블록과 발급 receipt의 확정성을 별도 보관. 공개 기본 인증은 `finalized`를 우선안으로 사용 |
| RPC transport | `request(method, params, signal)` 인터페이스로 주입. WSS와 HTTP를 교체 가능하게 구현 |
| WSS 수집 | 구독은 가속 수단. 블록 polling + `eth_getLogs` backfill을 정확성의 기준으로 사용 |

WSS transport는 요청 ID별 응답 대응, timeout, 연결 종료 시 pending 요청 정리, 재연결 후 cursor부터 누락 구간 회수, 요청/응답 크기 한도를 가진다. 브라우저 SDK에는 이 비공개 서비스 키를 내장하지 않는다. 지갑이 자체 RPC transport를 제공하거나 운영자가 관리하는 읽기 전용 연결을 주입한다. 인증 API 응답에 적힌 endpoint로 SDK가 자동 연결하지 않는다.

공식 근거: [GIWA 네트워크](https://docs.giwa.io/giwa-chain/en/get-started/connect-to-giwa), [EAS·SchemaRegistry 주소](https://docs.giwa.io/giwa-chain/en/giwa-ecosystem/dojang/contracts), [노드 구성](https://github.com/giwa-io/node), [확정성](https://docs.giwa.io/giwa-chain/en/network-information/diffs-ethereum-giwa). 실제 읽기 확인 결과는 문서 끝의 단일 기록에 둔다.

## 4. 분석 계약

### 4.1 자산과 시장 범위

초기 인증 단위는 `(subjectChainId, token, pool, quoteToken, venue, policyHash, configHash)`다. 우선 **한 풀 단위 인증**으로 범위를 명확히 한다. 여러 풀을 지원하면 개별 결과를 나열하고, 합산 정의 없이 하나의 자산 전체 점수로 합치지 않는다. `scopeHash`는 체인·토큰·풀·quote·venue·데이터 의미 버전을 포함하는 정규화된 scope의 해시다.

첫 DEX 후보는 현재 제품 fixture의 GIWA V2 단일 홉 경로다. 기존 라우터는 `0x50d356c7793d41c8b1d2a668f880d3a87aace649`이며 [지원 계약](https://github.com/errkat4up/DAMBI/blob/a6e1e807338debf25679ee1bae6617a712d9a204/contracts/core-v1/snapshot-selection.proposal.json)에 범위가 제한되어 있다. 이는 현재 거래량이 충분하다는 증거가 아니다. K0에서 연결된 RPC로 factory/getPair/token0/token1/ABI와 최근 Swap 로그를 확인한 뒤 대상 풀을 고정한다.

### 4.2 시간과 집계

권장 초기 구성은 `H=6시간`, 평가 간격 `Δ=60초`, 거래량 버킷 `60초`, 정기 발급 `15분`이다. **개발 시작값**이며 노션의 확정 수치나 운영 성능 약속은 아니다. 임계치 X1·I·n·X2·m과 스위칭 정의는 별도 기본 preset에 고정한다. 기존 진단 probe의 임계치를 검증된 기본 정책으로 승격하지 않는다.

- 평가 구간은 `(windowStart, windowEnd]`, 슬롯은 `windowStart + i×Δ`, `i=1…N`이며 `N=(windowEnd-windowStart)/Δ`다. 나누어떨어지지 않는 구간은 거절한다.
- 슬롯마다 event/block timestamp가 `t_i` 이하인 입력만 사용하고, 계산 시 해당 블록이 선택한 확정성에 도달했는지 확인한다. `windowEnd`는 기준 확정 블록의 timestamp 이하 마지막 grid로 고정한다. 이벤트 시각과 확정된 시각을 혼동하거나 미래 데이터로 과거 결과를 채우지 않는다.
- `passCount + warnCount + denyCount + unknownCount = N`. 미실행·자료 누락·자원 한도 초과 슬롯도 삭제하지 않고 unknown으로 남긴다.
- 비율은 각 건수/N이며 평가 완료율은 `(N-unknownCount)/N`. 정수 건수를 원본으로 보관하고 표시 반올림을 분리한다. `N=0`으로 발급하지 않는다.
- 초기 기본 preset은 R1/R2 기반 WARN 규칙이다. `denyCount=0`이며 UI에서는 차단 비율을 숨긴다. 향후 자산 차단 규칙 도입 시 정책/지원 버전을 올린다.
- `deny + fail_closed`, 개인 거래 금액·수신자·승인 정책의 deny는 자산 차단 건수에 포함하지 않는다.

누락 자료를 뒤늦게 회수해 과거 unknown 슬롯을 정정할 때는 당시 시각 이하 자료만 사용하고 새 evidence/sequence로 발급한다. 기존 인증서의 근거를 덮어쓰지 않는다.

슬롯 분류는 필수 규칙의 데이터·warmup·풀 정체성 조건을 만족한 경우에만 pass/warn으로 확정한다. 모두 clear이고 기존 established 조건을 만족하면 pass, 유효한 fired가 있으면 warn이다. 필수 입력이 불완전하면 unknown으로 집계하되, **이미 관측된 유효한 경고 근거는 별도로 보존하여 현재 위험에 표시**한다. 이는 기존 탐지기의 부분 관측 fired 의미를 지우지 않으면서 완료율을 부풀리지 않는 집계 규칙이다.

기존 R1 cumulative/R2에는 분석 lookback 앞에 최대 24시간 warmup이 필요하다. H=6시간, 슬롯별 lookback=6시간이면 약 36시간의 과거 입력이 필요할 수 있다. 각 슬롯에서 RPC 전체 이력을 다시 읽지 않고 영속 저장소의 같은 자료를 재사용한다. 기존 R2 작업량 제한을 서버에서도 적용한다.

### 4.3 체결 거래량

DEX의 검증된 `Swap` 이벤트만 체결로 집계한다. `Transfer`, reserve 증가, Mint/Burn을 체결량으로 세지 않는다. 가격·유동성 이력은 기존 Sync 기반 계산을 유지하고, Swap을 token/quote 방향으로 정규화하여 버킷별 `quoteVolume`을 별도로 만든다. 거래량은 해당 quote 토큰 단위이며 USD 가치라고 표시하지 않는다.

초기 V2 지원에서는 단방향 Swap의 quote side 유입 또는 유출 금액을 한 번만 센다. 양쪽 quote 금액이 동시에 양수이거나 지원 형태와 다른 이벤트는 임의 합산하지 않고 해당 버킷의 데이터 불완전 사유로 남긴다. 버킷도 `(start, end]`로 고정하여 경계 이벤트를 중복 집계하지 않는다. 이 규칙과 0 기준 전환은 K1의 교차 언어 fixture에 포함한다.

완전 수집한 무거래 버킷은 0, 수집하지 못한 버킷은 unknown이다. 원시 금액은 정수 문자열·decimals로 보관하며 JS Number로 변환하지 않는다. `quoteVolumePerBucket`용 입력/metric을 명시적으로 버전 확장한다. liquidity 필드를 거래량으로 재사용하지 않는다. 0을 포함한 상대 변화의 분모·최소 유효 거래량·방향 전환 정의는 신규 버전의 fixture로 고정하며, 정의되지 않은 0 나눗셈을 무한 변화로 세지 않는다. 기존 가격·유동성 계약 v2는 호환 경로로 유지한다.

### 4.4 현재 상태와 맞춤 기준

`currentRisk`, `currentRiskAt`, `freshness`, `coverage`를 분리한다. 최신 슬롯이 실패했을 때 과거 pass를 현재 정상처럼 표시하지 않는다. 최근 유효 경고는 시각과 함께 보여주되 기준보다 오래되면 stale로 표시한다. 기본 위험 enum은 `unknown | clear | warn | deny`이고, `clear`의 UI 의미는 ‘관측 범위에서 경고 미검출’이다.

기본 인증은 고정된 정책/설정 해시로 발급한다. 사용자 설정 변경은 별도 `custom` 결과이며 기본 인증의 이름·점수·UID를 재사용하지 않는다. 첫 버전의 맞춤 평가는 검증된 원본 이력을 기존 로컬 분석기로 평가하는 경로를 사용하고, 거래량 metric의 맞춤 평가도 해당 알고리즘 계약을 지원한 이후에만 허용한다. 지원하지 않는 metric을 조용히 누락하지 않는다.

## 5. EAS 스키마와 발급 수명주기

### 5.1 온체인과 근거 자료

스키마 원문·ABI·enum·정규화/해시 규칙을 `contracts/kkori-v1/`에 한 번 정의한다. 스키마 문자열 순서, resolver, revocable 값이 schema UID에 영향을 주므로 K1에서 고정한 뒤 등록한다. 초기 resolver는 별도 기능이 필요 없으면 zero address이며 SDK의 발행자 allowlist로 신뢰를 제한한다. 누구나 같은 스키마로 발급할 수 있다는 점을 issuer 검증으로 처리한다.

| 위치 | 필수 필드 |
| --- | --- |
| EAS 기본 envelope | uid, schema, attester, recipient, time, expirationTime, revocationTime, revocable, refUID |
| 대상 | formatVersion, subjectChainId, token, scopeHash |
| 관측 | windowStart, windowEnd, evaluationStepSec, observedBlockNumber, observedBlockHash, observationFinality |
| 기준 | policyVersion, policyHash, configHash, engineVersion |
| 결과 | expectedCount, passCount, warnCount, denyCount, unknownCount, currentRisk, currentRiskAt |
| 근거·갱신 | evidenceHash, evidenceURI, sequence |
| 오프체인 근거 | scope 원문, 정책·설정 원문, 슬롯별 결과/사유, warmup/누락 구간, 원시 이력 참조와 해시, 집계 결과, 정규화 버전 |

초기 GIWA 내 증명은 `recipient=token`으로 발급하여 이벤트 검색 대상도 자산에 결속한다. 수신 지갑 주소를 넣지 않는다. 풀 목록과 quote·venue는 해시로 결속된 scope 원문에서 검증한다. 인간이 읽는 버전 문자열과 실제 정책 해시는 함께 보관한다.

EAS 시간은 Unix seconds, 기존 SDK 내부 시간은 Unix milliseconds로 명시 변환한다. ABI의 uint256/블록 번호는 bigint 또는 10진 문자열로 다루고 JSON safe integer 범위를 검사한다. evidence/config/scope는 domain이 분리된 `SHA-256(UTF-8(JCS(...)))` 규약을 사용한다. EAS UID·selector 계산에는 EAS의 Keccak 규칙을 그대로 사용하며 SHA-256과 혼동하지 않는다.

근거는 content-addressed 경로로 불변 저장한다. 큰 원시 로그는 해시 목록으로 연결하되 모두 재조회 가능해야 한다. 발급 서비스는 발급 전에 manifest와 모든 참조 artifact를 재조회·검증한다. SDK의 서명 전 verified는 **EAS 상태와 최소 근거 manifest의 무결성·scope·집계 검증**을 의미한다. 필수 manifest가 없으면 `evidence_unavailable`, 해시가 다르면 `evidence_mismatch`이며 ‘분석 증명 확인됨’으로 표시하지 않는다. 전체 원본의 현재 가용성과 재계산은 상세 보기에서 별도 검증하며 `detailVerification=not_checked/verified/unavailable/mismatch`로 구분한다. 내려받지 않은 원본까지 확인했다고 표시하지 않는다.

### 5.2 발급·갱신·철회

1. 확정 블록까지 수집 완료 여부를 확인하고 슬롯과 report를 결정한다.
2. evidence 저장·재조회·해시 확인 후 발급 작업을 DB에 생성한다.
3. 작업 키 `(scope, policy/config, windowEnd, evidenceHash)`로 중복 발급을 방지한다. sequence는 `(attestationChain, EAS, schema, issuer, subjectChain, token, scopeHash)` 스트림에서 단조 증가하며 policy/config 변경만으로 초기화하지 않는다.
4. 서버 전용 signer가 `attest`한다. API/SDK에 발급키를 전달하지 않는다. 전송 후 연결이 끊기면 tx hash/nonce/receipt를 확인한 뒤 재개하며 무조건 재전송하지 않는다.
5. receipt·이벤트·`getAttestation`과 선택한 확정성을 확인한 뒤 조회 API에 게시한다. `submitted`, `confirmed`, `finalized`를 구분한다.
6. 정기 주기 또는 중요한 위험 변화에서 새 UID를 발급한다. `refUID`로 이전 UID를 연결하고 superseded 상태를 기록한다. 이전 활성 UID는 명시적으로 철회한다.
7. reorg가 관측 입력이나 발급 블록에 영향을 주면 관련 증명을 조회 목록에서 격리하고 rollback → 재계산 → 철회/재발급한다. 철회 완료 전의 상태도 표시한다.

schema와 개별 attestation 모두 `revocable=true`를 요구하고 유한 만료를 둔다. 만료 간격과 데이터 최대 나이는 확정 지연·발급 주기를 측정해 정한다. 단순히 캐시를 다시 읽은 시각으로 만료를 늘리지 않는다. `refUID` 연결만으로 이전 증명이 무효화되지는 않는다. [EAS envelope](https://github.com/ethereum-attestation-service/eas-contracts/blob/master/contracts/Common.sol), [스키마 등록](https://github.com/ethereum-attestation-service/eas-contracts/blob/master/contracts/SchemaRegistry.sol), [철회](https://docs.attest.org/docs/core--concepts/revocation).

### 5.3 최신 증명 선택

API의 `latest` 응답은 검색 후보이며 최신성의 증명이 아니다. 첫 버전은 로컬 신뢰 설정에서 활성 발행자 하나와 기본 preset/schema를 고정한다. 해당 scope의 EAS Attested 이벤트를 등록 시작 블록 또는 이미 검증한 cursor부터 현재 기준 블록까지 조회하고, issuer/schema/대상이 일치하는 가장 높은 발행 sequence를 먼저 결정한 뒤 그 인증서의 유효성을 판정한다. 최신이 만료·철회·설정 불일치 상태여도 낮은 sequence로 자동 후퇴하지 않는다. 동일 sequence의 서로 다른 내용은 충돌로 처리한다. schema/issuer 교체는 로컬 trust revision 변경으로 다루고 이전 스트림 캐시와 섞지 않는다.

이전 증명 payload 캐시는 재사용할 수 있지만 latest cursor·철회 상태는 계속 확인한다. 새로운 증명이 발견되었으나 본문/근거 검증이 실패하면 이전의 좋은 인증으로 자동 후퇴하지 않는다. 로그 구간이 빠졌거나 조회 예산이 끝나면 `latestStatus=unconfirmed`이며 최신 검증 완료로 표시하지 않는다. 초기 전체 검색은 prefetch에서 수행하고 서명 전에는 증분 조회를 사용한다. ‘최신’은 선택한 확정 블록까지라는 의미다.

검증 시작 시 선택한 확정 블록의 `(number, hash)`에 EAS 상태·schema·구현 조회와 로그 검색 상한을 고정하고 종료 시 canonical hash를 다시 확인한다. observation block은 별도로 대조한다. cursor에도 높이와 해시를 저장하며 불일치하면 마지막 일치 지점까지 되돌려 재검색한다. 여러 블록 시점의 상태를 섞어 verified를 만들지 않는다.

## 6. SDK 설계

### 6.1 공개 API 초안

```ts
// 새 공개 타입/함수의 형태를 설명하는 제안이다. 현재 SDK에 존재하지 않는다.
const kkori = createKkoriClient({ rpc, discoveryUrl, trust, limits });
await kkori.prefetch({ chainId: "eip155:91342", token, scope }, { signal });

const core = await createCore({
  ...existingConfig,
  kkori: { trust, limits, mode: "advisory" },
  ports: { ...existingConfig.ports, kkori },
});

const verdict = await core.check(request, { signal });
// verdict.decision/source: 기존 거래 정책의 의미 유지
// verdict.kkori: 자산별 verification, risk, metrics, scope, freshness
```

수동 경로는 `plan.kkoriCalls` → provider → `KkoriFactBatch` → `evaluate(plan, facts, scamFacts?, kkoriFacts?)`의 추가형 계약으로 한다. 기존 2·3개 인수 호출은 유지한다. `evaluate`는 계속 동기 함수이며 내부에서 RPC를 호출하지 않는다. 자산 상세 화면은 거래가 없어도 `kkori.inspect(subject)`로 검증 결과를 얻고 이후 `prefetch` 캐시를 공유한다.

자동 `check()`는 일반 Fact·스캠·꼬리의 독립 I/O를 시간 예산 내 병행한다. 꼬리 조회 실패로 개인 정책을 생략하지 않는다. 같은 request의 변경 불가능한 plan에 subject·trust/config revision·callId를 고정한다. multicall은 child별 자산/풀을 결속하고 중복 조회만 제거한다.

### 6.2 대상 추출

| 요청 | 꼬리 대상 및 제한 |
| --- | --- |
| ERC-20 Transfer | 디코딩된 전송 토큰과 chain. 수신자는 기존 개인 정책에서 별도 평가 |
| 기존 지원 GIWA V2 Swap | 디코딩된 관련 토큰과 실제 풀. 인증 scope에 없는 풀을 같은 토큰이라는 이유로 허용하지 않음 |
| 자산 상세 | 호스트가 명시한 chain/token/scope. 거래 판정은 생성하지 않음 |
| Approve/Permit | 후속 지원 시 승인 자산만 평가. spender 신뢰와 분리; 초기 버전에서 미지원이면 명시 |
| Native 자산·미지원/부분 해석 | 임의 ERC-20 주소로 추정하지 않고 not_applicable 또는 unsupported |

전송에는 거래 풀이 없으므로 설정된 지원 scope를 조회하고 ‘해당 풀의 분석’임을 표시한다. 동일 토큰의 다른 시장까지 평가했다고 표현하지 않는다.

### 6.3 검증 책임

**TS 어댑터**는 실제 RPC에서 chain ID·EAS/SchemaRegistry·schema·attestation을 조회한다. 고정된 계약 코드/구현과 허용 issuer를 확인하고 ABI를 엄격히 해석한다. EAS 프록시라면 프록시 코드만으로 구현을 고정했다고 간주하지 않고 구현 주소·코드/버전을 함께 확인한다. 서명된 발행자 필드를 API JSON에서 읽고 끝내지 않는다.

`getAttestation`의 uid/schema/attester/recipient/data, 발행·만료·철회, 허용 finality, observation block hash, 현재 체인 상태의 나이, policy/config/scope, evidence hash, latest 상태를 모두 검사한다. 미래 시각과 무기한 만료도 검증한다. upstream `isAttestationValid`는 UID 존재 확인에 불과하므로 유효성 검사의 대체로 사용하지 않는다. GIWA 실제 버전의 ABI·동작은 별도로 대조한다. [EAS 구현](https://github.com/ethereum-attestation-service/eas-contracts/blob/master/contracts/EAS.sol).

**Rust Core**는 pinned plan과 KkoriFact의 대상·callId·설정·시점·자료 크기·분모/건수·enum 불변식을 검증하고 결과를 결합한다. 외부 `verified:true` 하나로 승인하지 않고 검증 근거와 deadline을 전달한다. 이 구조의 신뢰 모델은 설정된 RPC와 호스트 provider를 신뢰하는 모델이며, Rust의 형식 검사가 악성 RPC를 암호학적으로 배제하는 것은 아니다. 수동 provider 주입은 기존 Fact와 마찬가지로 호스트의 신뢰 경계다.

Native는 실제 평가 시각에 `min(plan 만료, EAS 만료, 관측 자료 유효기한, 검증 기준 블록 유효기한)`을 계산하여 집행한다. provider의 deadline/verifiedAt으로 이 기한을 연장할 수 없으며 미래 검증 시각도 거절한다. 자동 check와 수동 evaluate는 같은 검증 함수를 사용한다.

### 6.4 상태와 합성

`KkoriReport`는 자산별로 다음 축을 독립 제공한다.

- `verification`: verified / not_found / invalid / unavailable / unsupported / not_applicable.
- `reason`: expired, revoked, stale, issuer_mismatch, schema_mismatch, scope_mismatch, reorg, evidence_mismatch, latest_unconfirmed 등.
- `risk`: currentRisk, currentRiskAt, 주요 근거. 검증 실패 자료의 위험값은 검증된 결과처럼 사용하지 않는다.
- `metrics`: 원본 건수, 고정 분모, 완료율, 관측 범위.
- `basis`: default/custom, 정책·설정·엔진, pool scope, UID, 관측·검증 블록과 시각.

기본 모드는 advisory다. 유효한 자산 경고는 기존 allow를 warn으로 올릴 수 있지만 기존 warn/deny를 낮추지 않는다. 인증 없음·조회 장애는 자산 deny나 pass로 만들지 않는다. 지갑이 필수 인증 정책을 선택하는 경우에만 해당 이유로 서명 진행을 제한한다. 이 제한의 원인은 자산 위험 차단과 구분하여 표시한다. 초기 꼬리 정책에는 자산 deny 규칙을 넣지 않는다.

캐시는 불변 payload/evidence와 변경 가능한 상태 검증을 분리한다. 키는 chain/EAS/schema/issuer/token/scope/policy/config/trust revision에 결속한다. prefetch 후에도 서명 직전 최신·철회·만료를 재확인한다. 같은 블록 재응답으로 lease를 연장하지 않는다. UI 승인 대기 중 deadline이 지나거나 요청·계정·체인·trust가 바뀌면 결과를 폐기하고 재검증한다. abort/dispose와 늦게 도착한 응답도 기존 runtime 규칙에 따라 처리한다.

## 7. 서버와 조회 API

서버는 기존 Rust 서버 workspace 안에 `crates/policy-server/kkori/` 실행 모듈을 두는 방향으로 시작한다. 인덱서·분석·발급·조회는 모듈로 분리하되 초기에는 한 서비스와 PostgreSQL로 운영할 수 있게 한다. 서명 기능은 별도 역할/설정으로 비활성화할 수 있게 하고, SDK root workspace에 서버 네트워크·DB 의존성을 끌어들이지 않는다.

| 저장 단위 | 핵심 내용 |
| --- | --- |
| 관측 블록·cursor | chain, height, hash, parentHash, finality, 수집 완료 범위 |
| 원시 이벤트·풀 metadata | blockHash/txHash/logIndex 중복키, factory/token0/token1/quote, 검증 근거 |
| 버킷·이력 | 체결 quoteVolume, reserve 상태, 시간 범위, missing 상태 |
| 평가 슬롯 | scope/policy/config/timestamp 유일키, 결과·이유·입력 참조 |
| 보고서·evidence | content hash, immutable bytes, 정책·설정·원본 이력 참조 |
| 발급 작업·인증 | sequence, idempotency key, tx/nonce, UID, receipt, expiry, revoke/supersede 상태 |

reorg 처리에서는 영향 블록 이후의 이력·버킷·슬롯을 무효화하고 cursor를 되돌린다. 이미 발급된 UID를 삭제해 이력을 숨기지 않고 영향받음과 철회 상태를 기록한다. 재시작 시 DB cursor와 체인 해시를 확인하고 이어간다.

API 초안:

| Endpoint | 역할 |
| --- | --- |
| `GET /v1/kkori/subjects/{chainId}/{token}?scope=...` | 지원 scope, 발행 상태, 최신 후보 UID, API의 기준 블록 |
| `GET /v1/kkori/attestations/{uid}` | 증명 후보·evidence 위치·서버 처리 상태 |
| `GET /v1/kkori/evidence/{hash}` | 해시로 주소화한 근거 manifest와 상세 자료 참조 |
| `GET /v1/kkori/scopes/{scopeHash}` | DEX/pool/quote와 지원 범위 원문 |

API는 chain 검증의 대체가 아니다. 최신 조회는 404(없음), 202(아직 처리 중), 503(조회 장애)을 구분하고 인증 없음으로 장애를 숨기지 않는다. 내용 불변 응답에는 hash/ETag를 사용한다. CORS, 응답 크기, pagination, 연결 timeout을 명시한다. evidence URI는 허용된 HTTPS 출처나 검증된 content-addressed 경로만 처리하며 응답에 포함된 임의 주소를 자동 요청하지 않는다. 공개 발급 endpoint는 만들지 않는다.

## 8. 파일별 변경 범위

| 경로 | 변경 책임 |
| --- | --- |
| `contracts/kkori-v1/` 신규 | schema, ABI, JSON 계약, hash 규약, 교차 언어 fixture |
| `crates/kkori-analysis/` 신규 | 고정 슬롯 집계·분류, evidence 생성용 순수 모델. scam-filter 호출 |
| `crates/scam-filter/src/` | 거래량 metric/버전 확장. 기존 v2 계산 결과 유지 |
| `crates/policy-server/kkori/` 신규 | RPC transport, DEX 인덱서, 저장소 migration, worker, EAS 발급, 조회 API |
| root·서버 workspace의 `Cargo.toml` | 순수 분석 crate와 서버 모듈의 member/path dependency 등록. 기존 서버의 scam-filter v2 호출 호환 유지 |
| `packages/core/src/types/kkori.ts`, `ports/kkori.ts` 신규 | subject/trust/limits/report/provider 계약 |
| `packages/core/src/adapters/kkori/` 신규 | discovery, EAS codec/verifier, 상태·payload 캐시, prefetch |
| `packages/core/src/adapters/shared/` | 필요 범위의 RPC transport/codec 공용화. 기존 HTTP 어댑터 호환 유지 |
| `packages/core/src/runtime/kkori-runtime.ts` 신규 | I/O 예산·취소·상태 확인과 JS/Native 전달 |
| `crates/dambi-core/src/session/kkori/` 신규 | 대상 추출, plan binding, 데이터 검증, report 합성 |
| `core.ts`, `types/plan.ts`, `types/verdict.ts`, `session/{config,mod}.rs` | 선택 설정·전용 채널·추가형 공개 계약 |
| `runtime/bridge.ts`, `crates/dambi-core-wasm/src/lib.rs` | 동등한 Native/WASM 평가 경로. 기존 export 보존. 빌드로 생성되는 WASM·선언 파일도 함께 갱신 |
| `packages/core/src/{index,adapters/index}.ts` | 공개 factory/type export |
| `examples/sdk-adapters/`, 관련 지갑 호스트 | 자산 상세 prefetch·전송 전 확인·결과 표시 |
| `scripts/sdk/test-suites.json`, 관련 tests/fixtures | 신규 검증 등록과 설치형 소비자 검사 |

새 서명/ABI 라이브러리는 필요 범위에서 버전을 고정한다. 서버는 기존 alloy 계열 타입과 검증된 EAS ABI를 우선 재사용한다. 브라우저 패키지는 현재 외부 JS runtime 의존성 없는 구조를 유지하는 안으로 시작하며, 필요한 소규모 codec은 기존 codec과 독립 EAS 테스트 벡터로 대조한다. 패키징·CI 전반을 별도 리팩터링하는 작업은 이 기능에 포함하지 않는다.

## 9. 구현 순서와 완료 조건

| 단계 | 상태 | 구현 내용 | 완료 조건·의존성 |
| --- | --- | --- | --- |
| K0 기준 확정 | 연결·대상 확인 완료 / 운영 preset·주기 미확정 | 최신 main 작업본, 기존 비공개 Nodit 설정의 HTTPS/WSS transport, DEX/pool·ABI·이력 가용성, preset·finality·운영 주기 고정 | 지원할 한 풀과 chain/RPC/EAS 설정을 재현 가능하게 확인. 발급키 없이 가능 |
| K1 계약 | 완료 | EAS schema·evidence/hash, 슬롯 분류, 거래량 단위/경계, SDK 타입·호환성 fixture | TS/Rust/ABI가 같은 벡터를 읽고 invalid 경계를 동일 판정. 기존 WindowRules 계약 v2와 신규 거래량 계약의 버전 dispatch 고정. K0 의존 |
| K2 이력과 분석 | 초기 V2 구현·검증 완료 | durable indexer, 버킷 거래량, 기존 탐지기, 고정 N 집계·현재 상태 | 누락/0/중복/reorg/재시작과 기존 탐지 회귀 통과. K1 의존 |
| K3 EAS 검증 어댑터 | 구현·로컬 검증 완료 | codec, discovery, trust·expiry·revoke·scope·evidence·latest 검사, prefetch | 로컬 EAS/가짜 RPC 정상·오류·재구성 검사 통과. K1 후 K2와 병렬 가능 |
| K4 SDK 결합 | 완료 | 대상 추출, 전용 Fact, Native/WASM, lifecycle·판정 합성 | 전송/지원 Swap, 기존 deny 보존, 수동·자동 API 호환. K3 의존 |
| K5 발급과 조회 | 영속 수명주기·브라우저 지갑 서명 연결 완료 / 호스트 스케줄 대기 | schema 등록 도구, 발급 worker·키 경계, API·철회/갱신 | 로컬 EAS에서 발급→검증→갱신→만료/철회 재현. K2/K3 의존 |
| K6 지갑 소비 | SDK 예제·패키지 소비 검증 완료 | 자산 상세·서명 전 카드, 승인 대기 재검증, Node/Chromium tarball 검증 | 같은 패키지로 두 환경 작동, 거래 정책과 자산/수신자 표시 분리. K4/K5 의존 |
| K7 Sepolia 수용 | 실제 등록·첫 발급·finalized SDK 검증 완료 / 갱신·철회 수용 대기 | 실제 schema 등록·소수 자산 발급/갱신/철회·읽기/지갑 확인 | 실제 UID·tx·관측 범위와 결과로 수용. 서비스 설정·발급 계정 필요 |
| K8 운영·Dojang | 미착수 | 자체 노드 전환, 지연/누락·재시작 운영, GIWA 협의 | 운영 준비와 공식 Wallet 편입 각각 완료 판정. 외부 협의 의존 |

권장 병렬 분담은 A=SDK/Core·WASM, B=분석·인덱서·DB, C=EAS verifier·발급, 통합 담당=계약·소비자 예제·최종 검증이다. K1 계약을 먼저 고정한 뒤 나눈다. `core.ts`, bridge, 공용 타입과 schema는 수정 담당을 하나로 정한다. 구현량에 맞춰 계약/분석/SDK/발급 단위로 커밋을 나누며 기록만을 위한 커밋 분리는 하지 않는다.

## 10. 검증과 수용 기준

| 검증 묶음 | 반드시 확인할 의미 |
| --- | --- |
| 집계 | 고정 N, 합계, 미실행/장애 슬롯 보존, fail_closed 분리, 최신 위험이 과거 통과율에 묻히지 않음 |
| 시장 입력 | Transfer 제외, Swap 중복 제거, quote 단위, 0/누락 구별, warmup, 미래 데이터 배제, 체인 재구성 |
| EAS | issuer/schema/recipient/chain/token/pool/policy/config 오류, expiry/revoke, 무기한·미래 시각, evidence 변조/부재 |
| 최신성 | prefetch 이후 철회/새 위험 증명, 로그 누락, 이전 정상 UID 재전송, 같은 블록 반복, finality 지연 |
| SDK lifecycle | plan의 소유권·일회 소비·TTL, abort/dispose, 요청/chain/trust 변경, 뒤늦은 응답, 수동 evaluate의 동기성 |
| 정책 회귀 | 정상 인증서 + 기존 deny → deny, 인증 장애 중 개인 정책 실행, kkori 미설정 시 기존 결과 동일 |
| 제품 대상 | ERC-20 전송, 기존 지원 GIWA Swap의 정확한 풀, multicall 결속, 미지원 입력 명시 |
| 발급 운영 | 중복 작업·전송 후 재시작·receipt 추적, 갱신/refUID/명시적 철회, reorg 후 재발급 |
| 배포 소비 | 같은 npm tarball의 Node/Chromium, WASM export·types·CORS·크기 제한, 비밀키 미포함 |

알고리즘 변경에는 기존 `crates/scam-filter/tests/{contract,reference}.rs`와 SDK 알고리즘 경계를 재사용한다. 신규 adapter/runtime 시험은 `scripts/sdk/test-suites.json`에 등록한다. EAS 통합은 선택한 실제 배포 버전에 맞는 계약으로 로컬 Anvil에서 먼저 검증하고, GIWA에서는 소수 자산으로 동일 수명주기를 확인한다.

지연은 초기 구동·prefetch 완료·재연결/워커 재시작 조건을 나눠 전체 요청 시간과 실패/불완전 비율을 측정한다. 기존 SDK의 2,500ms 목표는 참고 기준이며 꼬리의 실측 합격으로 간주하지 않는다. 큰 이력 수집·evidence 전체 재계산은 서명 직전 경로 밖에서 수행한다. 확정 지연을 감안한 freshness/timeout 한도는 K0에서 고정한다.

실행 검증 결과는 개발 시 `fixtures/sdk/README.md`의 해당 기능 구역에 검증 커밋/변경 범위·통과/실패·남은 문제만 한 번 기록한다. 이 계획에는 단계 상태만 갱신한다. 관련 변경이 없는 이미 통과한 시험을 문서 갱신 때문에 반복하지 않는다.

## 11. 남은 설정과 현재 확인 기록

현재 구현은 최신 main 기반 `kkori-certificate` 작업본에 있다. K7의 첫 발급 수용을 완료했으며, 갱신·철회 수용과 운영 기준·주기 확정이 남는다.

| 항목 | 현재 처리 방향 |
| --- | --- |
| DEX·풀·quote | 기존 GIWA V2 후보의 factory/getPair/token0/token1과 과거 seed 조회 확인 완료. 지원은 명시한 풀로 제한 |
| 기본 정책 파라미터 | 기존 규칙을 재사용하되 진단값과 제품 preset을 구분하여 계약 확정 |
| freshness·발급/만료 주기 | 실제 finality lag·인덱싱·발급 지연을 반영. safe를 finalized로 표시하지 않음 |
| 발행자·schema UID | 사용자 지정 공개 주소와 계산한 schema UID는 `contracts/kkori-v1/giwa-sepolia.example.json`에 고정. 실제 등록·서명 연결은 대기 |
| 운영 노드·보관량 | 기존 비공개 Nodit Business HTTPS/WSS 설정으로 시작. 긴 과거 로그·상태 조회 한도를 확인 후 필요 시 추가 endpoint/자체 노드 |
| 공식 Dojang | 별도 GIWA 협의 항목. SDK 로컬 개발을 막는 선행 조건 아님 |

2026-11-29 구현 상태와 남은 수용 항목은 위 단계표, 상세 검증 결과는 [SDK 검증 기록](../../fixtures/sdk/README.md#kkori-인증서-v1)을 따른다. 비공개 RPC 설정은 계속 저장소 밖에서 읽으며 GIWA 온체인 거래와 원격 서비스 배포는 실행하지 않았다.
