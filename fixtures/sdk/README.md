# SDK 정책 입력과 Native 회귀

## SDK 제품 스냅샷의 GIWA 스왑 범위

제품 선택에 `giwa/v2-router/swap-exact-eth-for-tokens@1.0.0`을 추가했다. 근거 거래는 [기록된 RPC 응답](giwa-sf0/rpc-evidence.json)의 `0x212c9856eee05e3dc92710267106842dcd44eb624668998b9079272136185cb9`이다. GIWA 테스트넷 91342에서 해당 라우터의 `0x7ff36ab5` 호출과 WETH → HYANGNO 단일 홉을 해석한다. 지갑의 지출 자산은 native ETH이고 풀에서 쓰는 입력 자산은 WETH다.

거래의 수령인, ETH 수량과 최소 출력은 서명할 원문에서 가져온다. 풀과 factory는 기존 확인 기록에 고정했다. `declared_route`에는 경로의 식별 정보만 넣고, 관측되지 않은 슬리피지, 준비금, 수수료 및 출력 추정값은 비워 둔다. LP, 역방향, 멀티홉 및 다른 토큰은 이 제품 선언의 지원 범위 밖이다. 선택 목록은 [고정 입력](resolved-decoders/selection.json)에 있으며 기존 799개와 선택한 6개 원본으로 805개 스냅샷을 재생성한다.

### S1 재개 기록 — t_439775dd

- 담당 branch: 제공되지 않음 / 구현 상태: 수정안 작성·검증 대기.
- 기준: `c2b1a34d8b32275e3a63d163abb349dff52b02fa`. 변경 범위는 공유 음성 입력 8개, Native 제품 Decoder 회귀, 동일 tarball의 Node/Chromium 소비 검사와 격리 입력 목록이다. 같은 91342·router·selector에서 다른 출력 토큰, 역방향, 멀티홉, 빈 경로, 단일 토큰 경로 및 ABI 절단 3종을 검사한다. 기존 양성·수량·수령인·미관측 assertion은 유지한다.
- 실행 결과: 실행하지 않음(통과·실패 수 미확인). 빌드·시험·CI 조회·커밋·푸시·RPC·독립 리뷰를 수행하지 않았다. 이번 변경은 회귀 보강이며 통과 또는 S1 완료 선언이 아니다.
- 다음 작업: 아래 Native·격리 생성 회귀 및 동일 tarball의 Node/Chromium 소비를 실행하고 QA·독립 리뷰한다. 유효 ABI의 미지원 경로는 Unknown 경고와 scamCalls 부재, 손상 ABI는 plan 거절·check fail-closed를 요구한다. 특히 고정 pool/factory 또는 declared_route 누출과 짧은 경로의 잘못된 디코딩 오류를 검사한다. 실패하면 Registry 원본과 선택 사본의 route 생성을 지원 경로에 한정하고 생성기로 snapshot·metadata를 재생성한 뒤 같은 검사를 다시 수행한다. 제품 805개 = 기준선 799개 + 선택 6개 및 재생성 바이트·metadata 일치 검사는 그대로 유지한다. 생성 snapshot·metadata·실행 증거는 수작업으로 작성하지 않는다.

재현 명령(실행 결과가 아님):

```sh
cargo fmt --all -- --check
node --test scripts/sdk/isolated-workspace.test.mjs
cargo test --locked -p dambi-core --test decoder_snapshot
cargo build --locked -p dambi-core --example fixture_runner
DAMBI_FIXTURE_BACKEND=native node --test fixtures/sdk/giwa-sf0/product-decoder.test.mjs
npm run sdk:verify:isolated
```

제품 tarball 소비는 빌드한 동일 후보를 `node scripts/sdk/verify-consumers.mjs --tarball <candidate.tgz>`에 전달한다. 이 경로는 설치된 제품 Decoder/WASM으로 저장된 실제 raw 요청의 두 `scamCalls`와 대상, 미지원 launchpad 요청 및 공유 음성 입력 8개를 Node/Chromium에서 검사한다. 정상 ABI 음성 입력은 manifest의 세 `$default` 분기를 겨냥하며, 별도의 ABI 절단 입력과 구분한다. 소비자에게 시험 Decoder를 전달하지 않는다. 새 수량·수령인 변형은 합성·미서명 회귀이지 추가 체인 관측이나 router 구현 동등성의 증거가 아니다. LP 및 새 프로토콜 지원은 추가하지 않는다.
## F3 — t_1045ef56 수동 plan 폐기 인계

- 담당 branch: 제공되지 않음 / 기준 parent `32e9bb8f70231b9489d2ae0ba48a473739c831bb` / F3 CI 피드백 대응 소스 변경 제안, 실행 검증 대기.
- 변경 범위: 공개 `discard(plan): void` → TS runtime/bridge → WASM → Native session. 기존 handle 조회·retire 규칙을 공유하며 판정·hook·I/O 없이 슬롯을 반환한다. 호스트와 분석 probe의 준비용 빈 Facts 평가만 교체한다. stateless Rust action runtime과 생성 WASM 선언의 `NativeCoreConstructor` 참조는 그대로 사용한다.
- CI 피드백 대응: 호스트 시험의 `prepare` mock을 실제 `ScamFactProvider` 메서드 타입으로 선언한다. 기존 `async () => undefined`의 좁은 반환형 추론은 새 취소 회귀의 `Promise<void>` 구현과 충돌하며, `satisfies`만으로는 추론형이 넓어지지 않는다. 호출 인자도 이 타입으로 직접 검사하고, 단일 호출+인자 검증은 기본 matcher 두 개로 동등하게 유지한다. 준비 전 폐기·늦은 plan 정리·취소 후 live check 독립성 assertions는 유지한다.
- 검증 결과: 제공된 피드백은 위 parent의 CI 실패 통지이며 실패 job/로그 본문은 제공되지 않았다. 링크 조회·빌드·시험을 실행하지 않아 이 수정이 해당 CI 실패 전체를 해소한다고 확정하지 않는다(통과·실패 수 미집계). QA·독립 리뷰·커밋·푸시 미수행. 실제 체인·서비스·snapshot 변경 없음.
- 재현 대기: `cargo test --locked -p dambi-core --test session`; 동일 소스로 `npm run core:build` 후 `npm run core:test:types`, `node --test packages/core/tests/runtime.test.mjs packages/core/tests/check.test.mjs packages/core/tests/adapters/scam-analysis-probe.test.mjs`; 확장에서는 `yarn --cwd browser-extension test backend/service-worker/__tests__/scam-filter.test.ts`. 전체 runtime 시험의 기존 selected fixture/Native runner 준비는 아래 Development 관련 절차를 따른다.
- 독립 리뷰 확인점: 단일 슬롯 즉시 재사용, 외부/복사 handle 거절, 재평가·중복 폐기 거절, hook 미발행, retained/evicted TTL 처리, clock 재진입, 기존 check 실패의 metadata·hook·슬롯 회귀, 늦은 준비 plan 및 준비 중 취소 후 live check 독립성, probe의 준비 실패·대상 불일치 정리. 이 두 호출처 전환 외의 호스트 작업을 F3 대기로 묶지 않는다.

## F5 — 동일 인정 블록 온체인 어댑터 진행 기록

### F1 공개 진단 계약 교정 — 검증 대기

- 작업: `t_18cd83b0` / 담당 D / 실제 branch 미확인 / 제공 parent `90afe501163476fcb922b97bc92adff526f8d621` / 상태: 수정안 작성·검증 대기.
- 변경 범위: lifecycle의 기한 만료 pending evaluate 기대값을 `trust_expired`로 교정했다. 새 plan의 `CoreError(POLICY_EXPIRED)`와 구분하며 정확한 기한 및 기한+1ms에 별도 live handle을 평가한다. deny·fail_closed·진단 assertion과 기존 복구/재시작 경로는 유지한다.
- 기본값: replacedPlan/revokedPlan은 `fail_closed + trust_expired`, revokedRefresh는 `resolves`로 고정했다. 다른 기대값은 거절한다. scope·일반 limits·공식 test-only key는 fixture에서 제공하며 독립 패키지 선택과 입력/F1 SHA 결속은 유지한다.
- 남은 입력 기본값: 제공 소스에는 F1의 nested `trust.registry` 정의·signed `registry_ref` schema·권한 시험 정책 원문이 없어 이 세 항목은 기존 검증 입력을 유지한다. 이 부분의 기본값 요청은 미완료이며 임의 wire alias나 정책을 만들지 않았다.
- 검증: 이번 수정의 빌드·시험·QA·독립 리뷰·커밋·푸시는 수행하지 않았다. 신규 통과/실패 수 및 실행 로그 없음.
- 다음: 동일 F1 설치 패키지와 기존 JSON으로 `packages/core/tests/adapters/onchain-policy-core.test.mjs` 전체를 이름 필터 없이 실행하고 TAP 및 패키지 provenance를 독립 검토에 전달한다. 실행 절차는 Core README를 따른다. 실제 로컬 체인 소비자 deny와 F5 전체 수용은 별도 통합 대기다.

### Reviewer #71 — ABI 음성 대조 및 실제 F1 주입 회귀

- 작업: `t_18cd83b0` / 담당 D / 지정 작업 경로 `sdk/t_18cd83b0` / 제공 parent `e09fd66342a711251e9d4728442eeabe0d3c617b` / 상태: 수정안 작성·검증 대기. 실제 branch·작업 트리는 확인하지 않았다.
- 변경 범위: fake RPC의 길이 기반 eth_call 분기를 제거하고 F4 `3fab6d8b`의 solc 0.8.28 methodIdentifiers와 전체 canonical calldata를 대조한다. 잘못된 selector·offset·length·padding·scope·version·truncation·trailing byte 음성 대조를 추가했다. fixture 자체 assertion 오류의 teardown 실패는 유지한다.
- 실제 Core 경로: 기존 HTTP-envelope 양성 대조와 임의 오류 허용 검사를 실제 F1 SDK 주입 통합 진입점으로 교체했다. 공식 테스트 전용 키로 registry_ref 포함 원문을 서명하고 실제 F5 source를 공개 createCore에 직접 전달한다. active deny·INVALID_SIGNATURE·동일 원문의 revoked POLICY_EXPIRED를 구분한다. v2/v1 plan 교체·폐기·장애 유예/기한 중단/복구·재시작·재개·reorg·chain mismatch 회귀를 작성했다.
- 필요한 입력: F1의 production JS/WASM 설치 패키지, 동일 SHA의 실제 registry_ref·Core trust/limits·deny/allow 정책 draft·원문 요청·정확한 plan 오류/폐기 refresh 계약. 이 기준선에 없는 F1을 복제하지 않으며 입력 누락은 실패다. HTTP/stub/skip 대체는 없다. 실행 변수·JSON 입력 계약은 Core README의 F1/F5 integration inputs 절에 있다.
- 검증: 제공 리뷰의 독립 VM 60/60은 이전 SHA의 전달받은 결과다. 이번 수정에 대해 빌드·시험·QA·독립 리뷰·커밋·푸시·체인 연결은 수행하지 않았다. 신규 통과·실패 수와 재현 로그 없음.
- 다음: 실제 F1/F5 두 전체 SHA와 입력/패키지 provenance를 지정해 독립 통합 실행 후 TAP 결과를 인수한다. F1 승인 전 대기·실제 로컬 체인 소비자 deny·Ethereum Fact 연결·F5 전체 수용은 계속 열어 둔다. 아래 HTTP 양성 대조 관련 기록은 이전 구현 이력이며 현재 통합 게이트의 근거가 아니다.

### F1 RegistryObservation 반환 형식 후속 수정

- 작업: `t_18cd83b0` / 담당 D / branch 정보 미제공 / 제공 parent: `2a6748a92b6034f54821c89aa4221a7eb9784271` / 상태: 수정안 작성·검증 대기.
- 변경 범위: 실제 어댑터 반환의 `chainId`·`blockNumber`를 범위 검증한 숫자로, `sequence`를 숫자 `version`으로 교정했다. 동일 hash-bound `read(bytes32,0)`의 `digest`를 `payloadDigest`로 전달하고 설정한 `finality`를 포함한다. 서명 원문, 초/ms 단위, 첫 관측 시각, 캐시 기한과 오류 의미는 유지한다. 별도 범용 port 계약은 추가하지 않았다.
- 회귀: fake RPC의 기본 digest는 원문 UTF-8의 SHA-256으로 생성한다. 정확한 반환 구조, safe/finalized, 0·최대 안전 정수 경계, 초과 chain 설정·블록 응답·버전 거절, 최종 블록 재확인, digest 변경 reorg와 폐기 상태를 검사한다. 기존 실제 WASM 양성 대조 및 잘못된 서명 거절 assertion은 보존했다.
- 검증: 이번 응답에서 시험·빌드·QA·독립 리뷰·커밋·푸시·체인 연결을 수행하지 않았다. 통과·실패 건수 없음. 재현은 Core README의 workspace-types 후 두 onchain-policy 시험 파일 실행 순서를 따른다.
- 다음: 제공 리뷰의 F1 `17a7dfae43726e838284a714afd38b88a26c4300` 실제 엔진과 유효한 signed registry_ref 양성 대조·잘못된 서명·scope·폐기 교차검증을 별도로 수행해야 한다. 현재 baseline의 HTTP 양성 대조를 F1 온체인 양성 설치로 간주하지 않는다. 실제 로컬 체인 소비자 deny 및 F5 전체 수용은 별도 통합 대기다.

### QA 재후속 — 실행 가능한 타입 검사 선행 단계

- 작업: `t_18cd83b0` / 담당 D / branch 정보 미제공 / 제공 parent·검토 SHA: `a89832ca00958fd1a5ff3ecdbb78369ca3673ac7` / 상태: 수정안 작성·검증 대기.
- 전달받은 QA: 프로젝트 타입 검사·TypeScript 출력은 각각 종료 0, 독립 소비자 검사는 종료 2이며 decoder subpath TS2307이 다시 보고됐다. 앞선 문서 수정만으로 QA 실행 순서가 바뀌지는 않았다.
- 변경 범위: `verify-consumers.mjs --workspace-types [--tsc 경로]`에 소스 검사 → TS 출력 → 기존 decoder packaging → 원래 strict NodeNext 소비자 검사를 직렬 연결했다. 첫 실패에서 중단하며 runtime fixture는 이 모드에서 import하지 않는다. 기존 tarball 검사에는 자동 빌드를 추가하지 않았다.
- 회귀: 저장소 밖의 실제 설치 패키지에서 decoder JS·선언을 일시 이동해 실제 compiler의 해당 subpath TS2307을 요구하고, 원본 복구 후 기존 전체 계약·예제 검사를 그대로 실행한다. assertion·decoder import를 삭제하지 않으며 ambient 선언·source alias·생성 snapshot 제출로 우회하지 않는다.
- 재현: QA compiler를 사용하는 명령은 `node scripts/sdk/verify-consumers.mjs --workspace-types --tsc /toolchain/bin/tsc`. 설치 패키지 회귀는 기존 도구와 완성된 패키지를 준비한 뒤 `node scripts/sdk/verify-consumers.mjs --node-only`로 실행한다. 이들은 실행 예정 명령이며 결과 로그가 아니다.
- 제한: 기존 두 `tsc -p` 뒤에 decoder 생성 없이 독립 `tsc`만 실행하는 명령열은 여전히 불완전하다. package export·생성기·tsconfig는 이번 허용 수정 경로가 아니며, compiler 자체가 별도 생성기를 실행한다고 가정하지 않는다. QA는 위 명시적 gate 또는 동일한 생성 선행 순서를 사용해야 한다.
- 검증: 이번 응답에서 빌드·시험·QA·독립 리뷰·커밋·푸시·체인 연결을 수행하지 않았다. 통과·실패 건수 없음. F1/F4 최종 계약 연결, 긍정 수명주기·미완료 plan 무효화, 실제 로컬 체인 소비자 deny 및 F5 전체 수용은 아래 기록대로 대기다.

### QA 후속 — decoder 선언 생성 선행 단계

- 작업: `t_18cd83b0` / 담당 D / branch 정보 미제공 / 제공 parent·검토 SHA: `45596b966ace5f5b21c1cbe041459aef973f4e78` / 상태: 수정안 작성·재검증 대기.
- 제공 QA 결과: TypeScript 프로젝트 검사와 TypeScript 출력 명령은 각각 종료 0, 독립 소비자 타입 검사는 종료 2이며 `@dambi/core/decoders`의 TS2307이 보고됐다. 이는 전달받은 결과이며 이번 응답에서 실행한 검사가 아니다.
- 변경 범위: Core README의 F5 재현 순서에 기존 `build-decoders.mjs`를 추가했다. package export는 `dist/decoders.d.ts`를 가리키며 단독 `tsc`는 이 생성 단계를 대신하지 않는다. decoder import·기존 assertion은 유지하고 ambient 선언이나 source alias로 우회하지 않는다. 생성 snapshot·metadata는 제출하지 않는다.
- 회귀: 공개 onchain 옵션·PolicySource 호환성의 양성/음성 타입 사례를 추가했다. 독립 소비자 검사기는 전체 Core 타입 회귀도 저장소 밖에 복사해 실제 설치 tarball에 대해 QA와 같은 strict NodeNext 옵션으로 검사한다. 기존 예제 타입·Node/Chromium 실행 검사는 유지한다.
- 검증: 이번 수정 후 실행 건수 없음. 빌드·시험·QA·독립 리뷰·커밋·푸시·RPC 연결을 수행하지 않았다. 다음은 Core README의 생성 단계 포함 재현 명령과 `node scripts/sdk/verify-consumers.mjs --node-only` 실행이다. 후자는 이미 빌드된 패키지와 기존 소비자 도구가 필요하며 자동 빌드하지 않는다.
- 남은 범위: 아래 F1/F4 계약·긍정 수명주기 연결 제한은 해소했다고 주장하지 않는다. 소비자 타입 검사 보완은 실제 로컬 체인 deny 전파나 F5 전체 수용의 대체물이 아니다.

- 작업: `t_18cd83b0` / 담당 D / branch 정보 미제공 / 제공 parent: `214273829df6e1a6f4b87f589bcf4e08a011c5a0`.
- 이번 변경: 실제 `onchain-policy.ts`, adapter export/오류, loopback fake RPC, transport 회귀와 `onchain-policy-core.test.mjs`의 실제 Core 음성 신뢰 경계 회귀. F4 tuple·scope 호출, hash 고정·재확인, 원문/base64, chain/code 검증, 취소·timeout·동일 블록 기한·재시작을 구현했다.
- 실행 상태: 빌드·시험·QA·독립 리뷰 미실행. 통과/실패 수 없음. 커밋·푸시·RPC 실연결·배포를 수행하지 않았다. 재현 명령과 제한은 Core README의 F5 절에 있다.
- 남은 계약: 제공 소스에는 F1 policy port·registry trust 설정·signed registry_ref schema·Core/Rust 집행부가 없다. 리뷰가 명시한 registryState 시간 필드를 연결했지만, 최종 F1 타입/단위/설정과의 컴파일·실행 일치는 아직 검증하지 못했다. 긍정 설치, 교체/폐기의 미완료 plan 무효화, 장애 중 기한 내 사용/기한 후 중단, 독립 소비자 deny를 통과했다고 표시하지 않는다.
- 다음: F1/F4 최종 소스에서 계약을 대조하고 위 긍정 수명주기 회귀를 연결한다. 현재 Core 시험은 손상 서명이 네트워크 성공만으로 승인되지 않는 음성 시험이며 전체 수용 대체물이 아니다. 실제 로컬 체인 통합·QA 재현 로그·독립 리뷰는 별도 대기다.

### 이전 인계 기록 — 아래는 구현 전 기준선의 차단 사항

아래 기록의 “이번 변경은 기록뿐”과 “구현 미완료”는 이전 제출을 설명한다. 위 신규 구현·남은 계약 상태와 구분한다.

- 작업: `t_18cd83b0` / 담당 D / branch 정보 미제공 / 상태: 선행 인터페이스 확인 대기, 구현 미완료.
- 제공 기준: `3e5804144fbb5f18bc62448e70c892c02c016645`. 실제 작업 트리·커밋 포함 여부는 확인하지 않았다. 이번 변경은 이 인계 기록뿐이다.
- 검증: 빌드·시험·RPC·QA·독립 리뷰 미실행. 통과·실패 건수는 없으며 커밋·푸시·배포도 수행하지 않았다.

### 제공 기준선과 승인 계획의 연결 문제

제공된 `packages/core/src/adapters/policy/policy-api.ts`는 기존 `PolicySource`로 서명 envelope를 반환한다. 제공된 Core README와 `packages/core/tests/adapters/policy-api-core.test.mjs`는 갱신 실패 시 기존 정책 유지 및 교체 후 기존 plan의 snapshot 고정을 명시한다. 반면 F5에는 조회 불가와 확인된 폐기의 구분, 인정 블록에 결속된 사용 가능 기한, 새 활성 버전 확인 시 구버전 plan 무효화가 필요하다. 이 차이는 HTTP 동작을 변경해 해결하면 안 된다.

구체적으로 `v1 plan → v2 활성 확인 → v1 evaluate`는 현재 HTTP 회귀에서 v1 평가 성공을 요구한다. 온체인 경로에는 별도의 무효화 집행이 필요하다. 또한 폐기를 단순 fetch rejection으로 전달하면 기존 정책 보존 동작 때문에 폐기가 집행되지 않는다. 어댑터가 조회 시각만 갱신하거나 envelope에 임의 metadata를 붙여도 Core의 기한 집행을 대신할 수 없다.

제공 자료에는 다음 구현 계약이 없다.

1. **F1/F3 Core 연결:** 활성·폐기 상태와 인정 블록·최종 사용 기한을 받는 공개 port 타입, TS runtime→WASM→Rust 전달 및 plan 무효화 인터페이스. 관련 `ports/policy.ts`, `core-runtime.ts`, Rust session과 WASM bridge는 이번 수정 허용 경로에도 없다. 제공된 공개 export만으로 후속 구현의 존재나 형식을 가정하지 않는다.
2. **F4 Registry 연결:** 고정 ABI, scope 인코딩, 활성 버전·폐기 상태·서명 envelope 조회 함수 및 반환 형식, 기대 runtime code 또는 검증 가능한 인터페이스 식별 계약. 이 자료 없이 selector나 ABI tuple을 임의로 정하지 않는다.
3. **공동 wire 계약:** 서명 원문의 `registry_ref` 형식과 버전·scope 결속 방식. parser·schema·publisher의 합의된 변경이 필요하며 기존 HTTP의 `registry_ref: null`은 유지해야 한다.

### 필요한 인계와 권장 처리

**확인 요청:** F1/F3·F4의 위 인터페이스를 포함하는 후속 기준 커밋과 해당 소스를 제공해 이 카드에 연결할지, 아직 없다면 A/B가 공동 계약을 먼저 인계하도록 이 카드의 해당 부분을 대기시킬지 확인한다. 승인된 F0의 구버전 plan 무효화 방향 자체를 다시 결정해 달라는 요청은 아니다.

권장안은 A/B의 실제 타입·ABI를 인계받아 D가 `onchain-policy.ts`와 공개 adapter export, fake RPC 및 소비자 회귀를 구현하는 것이다. 기존 HTTP 시험의 snapshot 고정 assertion은 그대로 보존한다. 미지원 hash 기반 조회는 명시적으로 거절하고 `latest`로 폴백하지 않는다. 확정성 tag·허용 블록 지연·갱신 주기는 명시적 주입 설정으로 받고 GIWA에서 검증된 수치라고 주장하지 않는다.

이 인계 전에는 기존 Core에 연결 가능한 온체인 `PolicySource`를 제공했다고 표시하지 않는다. fake RPC 회귀 실행 로그와 독립 리뷰는 구현 후 대기 항목이며, 실제 로컬 체인에서 소비자 deny까지 전달하는 검증은 별도 통합 카드다. 문서 작성이나 fake RPC 성공만으로 F5 전체 수용을 선언하지 않는다.

## Scam Filter — SF0 연결 정보 확인

2026-10-19, [계획서 SF0-1](../../docs/scam-filter/mvp-design-plan.md#sf0-1--연결-대상측정-근거-확인) 범위에서 전달받은 연결 정보와 대표 거래를 공개 RPC에 읽기 전용으로 대조했다. **수동 RPC 확인 6개 항목 일치·0개 불일치:** 체인 ID, pair의 factory, factory의 getPair, token0·token1 구성, 대표 거래의 블록·성공 상태, pair의 Sync→Swap 순서. 자동화 시험 통과 수나 전체 DEX 검증을 뜻하지 않는다.

- 연결: GIWA Sepolia `91342`, `https://sepolia-rpc.giwa.io/`, 조회 User-Agent `curl/8.5.0`.
- factory: `0xd51d7c2a3b9b0f6876336c165adda94468500c47`; 대표 pair: `0xcaafb95fc292c10a526f03fa480407bb438dac67`.
- token0: `0x0274c57358c3a6b8a08b7297ba51665c303a471f`; token1·quote(WETH): `0x4200000000000000000000000000000000000006`.
- 주소 관계의 기준 블록: `39,055,355` (`2026-10-19T09:01:11Z`), 해시 `0x80e9bde215739cc0211e75b6c77440989b687d1ea02772314aa87e17c3d3732f`. 해당 블록의 `pair.factory()`와 `factory.getPair(token0, token1)`이 위 주소와 일치했다.
- 대표 Swap: `0x212c9856eee05e3dc92710267106842dcd44eb624668998b9079272136185cb9`, 블록 `39,044,394`, receipt `status=1`; 위 pair의 log index `14→15`에서 Sync→Swap을 확인했다. 실제 호출 대상은 `0x50d356c7793d41c8b1d2a668f880d3a87aace649`, calldata selector는 `0x7ff36ab5`이며 당시 미확인한 Decoder 연결은 아래 SF0-3에 기록한다.
- 제공 자료 검토: [giwa_handoff.tgz](/Users/spu/SDKdambi/giwa_handoff.tgz)의 Python 스크립트 5개·`giwa_pairs.json`·`giwa_collect2_run.log` 총 7개 파일을 읽었다. 스크립트는 실행하지 않았으며 압축 내용을 작업 폴더에 풀지 않았다. JSON의 수집 head는 `39,042,771`, 중복 없는 페어 42개이며 대표 pair·토큰 주소는 위 대조 결과와 일치한다. 수집 head와 주소 검증 head를 같은 시점으로 합치지 않는다.
- 수집 근거: 스크립트의 RPC·factory·User-Agent, V2 selector/topic과 검증 대상 주소를 확인했다. 완전한 ABI JSON·배포 소스 출처는 미포함이다. 비페어 Sync 탐색 대상은 `0xad153c844ccac3d2ea991170624200e54730be74`이며, 서비스에서는 기존 계획대로 검증된 페어 주소로 로그를 제한한다.
- 실행 로그 범위: `giwa_collect2.py`는 기록된 `pairBlock`부터 `min(pairBlock + 259,200, head)`까지 10,000블록씩, 동시성 3으로 조회한다. 3개 페어 각각 26조각·실패 0·재시도 0, 소요 0.8/0.8/4.2초로 기록됐다. HYANGNO는 34개 이벤트 요약이다. 이는 블록을 시간으로 환산한 약 72시간 수집이며, 24시간 SDK 성능·timeout 비율을 입증하지 않는다.
- 자료 해석 제한: `giwa_collect.py`의 생성 블록 이진 탐색은 RPC 오류·누락을 코드 없음으로 처리한다. 따라서 이 자료만으로 `pairBlock`을 검증된 생성 시점·시장 나이 A·첫 72시간의 확정 경계로 사용하지 않는다. 대표 페어의 `31,390,683`은 이후 SF0-3에서 별도 PairCreated 근거로 확인했으며 다른 페어까지 검증한 것은 아니다. `giwa_collect2.py`의 활동 조회도 실패를 빈 목록으로 바꿀 수 있고, WETH 방향을 심볼로 고르므로 서비스에 그대로 재사용하지 않는다.
- 누락·증빙 범위: 유동성 샘플링은 2,126/2,126/1,740개 요청 중 0/3/3개 실패가 기록되어 있다. 누락을 제외한 곡선의 급감·회복 수치는 참고값이다. 최대 로그 한도·1초 간격·head−100만 블록 응답·기존 24시간 지연/재시도 비율의 원응답은 미포함이다. 원천 이벤트 JSON과 전체 reserve 시계열도 없어 이 압축파일만으로 SF0-4의 고정 replay 입력이 준비된 것은 아니다.
- SF0-1 검토 범위: 자료 검토는 완료했지만 위 보고값을 독립 검증 완료로 승격하지 않는다. 당시 빌드·시험·RPC 재조회·커밋·푸시는 하지 않았으며, 이후 확장 Service Worker 실행 결과는 아래에 기록한다. Decoder 연결·고정 입력 준비는 별도다.
- 후속 검증 범위: 생성 시점·RPC 한도·누락 처리 등은 기존 SF4 데이터 계약에 따라 필요한 범위만 검증하며 새 보고서·400개 표본 조사·전체 재측정을 선행 조건으로 추가하지 않는다. 전체 진행 상태는 계획서에만 표시한다.

### SF0-2 확장 RPC 접근 확인

2026-10-21, 사용자가 [giwa-sw-rpc-check.js](../../browser-extension/scripts/giwa-sw-rpc-check.js)를 실행해 전달한 콘솔 결과를 검토했다. **실제 Service Worker RPC 조회 3개 통과·0개 실패**, 모두 HTTP 200·`stage=result`, 최종 `passed=true`다. 실행 기준 시각은 `2026-10-20T20:25:01.821Z`(한국시간 **2026-10-21 05:25:01.821**). 에이전트의 직접 실행 결과가 아니라 사용자 실행 결과를 인수한 기록이다.

- 실행 환경: Dambi `0.2.3`, extension ID `gpkbgomebnpbpoeppflafcmekjojkgdb`, `chrome-extension://gpkbgomebnpbpoeppflafcmekjojkgdb/js/background.js`, macOS Chrome `154.0.0.0` 기본 UA, GIWA 공개 endpoint. `grantedHostPermission=true`, `<all_urls>` 선언, CSP는 `script-src 'self' 'wasm-unsafe-eval'; object-src 'self'`다.
- 조회 결과: `eth_chainId` → `91342` / **144ms**; 기준 블록 `39,055,355`의 `getReserves` → ABI 3 word 응답 / **40ms**; 블록 `39,044,394`의 대표 pair 로그 → 지정 Swap 거래의 Sync·Swap 포함, 로그 **2개 / 31ms**. reserve 수치의 정확성·전체 이력 완전성을 검증한 시험은 아니다.
- 적용 범위: UA 변경·프록시·권한 변경 없이 해당 SW에서 순차 직접 fetch가 성공했다. 요청별 진단 timeout 8초·재시도 없음이며 설정·저장소·체인 상태를 바꾸지 않는다. 단발 요청 지연으로 24시간 이력·p95·전체 분석 시간 예산·장기적인 403/429 부재를 보장하지 않는다.
- 이전 준비: 2026-10-19 소스·기존 빌드의 manifest 정적 확인과 구문 검사 1개 통과·0개 실패를 마쳤다. 브라우저 제어 도구의 내부 관리 페이지 접근 제한은 우회하지 않고 사용자 실행으로 확인했다. 이번 결과 인수는 문서만 갱신했으며 기존 조회·구문 검사·빌드·시험을 반복하지 않았다.
- 남은 통합: 기존 `service-worker/chains/chain-config.ts`에는 `91342`가 없어 `rpcClient(91342)`는 아직 미지원이다. 직접 fetch 성공과 SDK/기존 클라이언트의 GIWA 지원 완료를 구분한다. 다음은 SF0-3 대표 요청의 Decoder·실제 대상 연결이며, RPC 서비스 경로 연결은 SF4에서 필요한 범위로 진행한다.

### SF0-3 대표 요청의 Decoder·실제 대상 연결

2026-10-21, [GIWA 고정 입력·선언·시험](giwa-sf0/)을 추가했다. 현재 소스의 Native `fixture_runner` 빌드 성공, [Decoder 회귀 시험](giwa-sf0/decoder.test.mjs) **6개 통과·0개 실패**. 첫 실행의 양성 2개 실패는 시험에서 `decoder_id` 위치를 잘못 참조한 문제였으며 실제 반환 계약에 맞춰 교정했다. 기존 Core·제품 snapshot·알고리즘은 변경하지 않았다.

- 실제 Swap: 저장한 원문 요청을 현재 Core의 `DecoderRegistry.install → route_request`로 처리해 HYANGNO·대표 pool·factory를 확인했다. router의 `factory()`·`WETH()`도 Swap 기준 블록에서 대조했다. 근거는 [선별 RPC 응답](giwa-sf0/rpc-evidence.json)에 둔다.
- 제한된 선언: GIWA의 확인한 router·selector 및 대표 페어만 허용한다. 다른 토큰·역방향·다중 경로·짧은 path는 `Unknown`, 다른 체인·router는 선언 미일치로 처리한다. 두 선언은 **시험용**이며 전체 GIWA·신규 토큰·기존 SDK의 지원 완료가 아니다. LiveField·slippage 기본값도 실측값이나 위험도 결과가 아니다.
- LP 구분: 표준 `addLiquidityETH`는 **합성·미서명 calldata**의 토큰·수량·pool·factory 연결만 확인했다. 실제 router에서 실행되는 경로인지까지 증명하지 않는다. 관측한 실제 LP 거래 `0x55f28ca8295e4526361edfc735b3eedb69052051591c52d98fac06b278ef3578`는 다른 대상의 `0x08cb1051` 복합 호출이므로 미지원으로 유지한다.
- 추가 근거·남은 문제: 위 실제 LP receipt의 factory `PairCreated`로 대표 페어 생성 블록 `31,390,683`을 확인했다. 실제 **표준 router LP 거래와 지원 진입점 확인**은 남아 있다. WASM·제품 배포 경로·실제 스캠 분석은 이번 검증 범위가 아니며, 온체인 거래를 생성하지 않았다.

아래는 통과한 검증의 재현 명령이다. 관련 변경이 없으면 반복하지 않는다.

```sh
cargo build --locked -p dambi-core --example fixture_runner
DAMBI_FIXTURE_BACKEND=native node --test fixtures/sdk/giwa-sf0/decoder.test.mjs
```

### SF0-4 시험 사례·고정 입력 준비

2026-10-21, [scam-cases.json](giwa-sf0/scam-cases.json)과 [자료 무결성 시험](giwa-sf0/scam-cases.test.mjs)을 추가했다. **합성 스냅샷 4개·수작업 기대 사례 12개 준비, 무결성 시험 4개 통과·0개 실패.** 제품 코드·알고리즘·stub은 구현하지 않았으며 RPC 조회·빌드·기존 SF0-2/3 시험을 반복하지 않았다.

- 스냅샷: 무변화·단방향 계단·반복 반전·조회 구간 누락. reserve는 정수 문자열이고 누락은 0으로 채우지 않는다. 주소 식별 근거만 SF0-3 자료를 재사용하며 수치·상대 시각·decimals는 합성 설정이지 실제 GIWA 관측값이 아니다.
- 기대 사례: R1 횟수 등호, R2 과거 밀집·정확히 X2 간격·B/T 경계·최신 동률·생성 직후 짧은 창, 부분 이력의 발동 유지/판정 불가, 초기 상태 미확정, 미지원 요청·미해결 풀, 신규 풀의 미발동을 포함한다. 사건 배열은 조건 충족이 이미 주어진 수작업 입력이며 스냅샷에서 계산하지 않았다.
- 확인 범위·남은 연결: 시험은 시각·격자·명시적 누락·정수 정밀도·자료 참조·형식 및 손상 입력 거절만 확인한다. **12개 탐지 사례의 실행 통과가 아니다.** SF1에서 버킷·사건 생성·warm-up·입출력 계약과 연결 기대값을 합의하고 실제 탐지 및 원천 로그 재생 연결은 이후 구현·인수 단계에서 확인한다. SF0-3 실제 LP 연결은 사용자 결정대로 미완·보류한다.

재현 명령(관련 변경이 없으면 반복하지 않음):

```sh
node --test fixtures/sdk/giwa-sf0/scam-cases.test.mjs
```

### SF1 공개·데이터·신뢰 계약

2026-10-21, `feat/scam-filter`의 [contracts/scam-filter-v0.1](../../contracts/scam-filter-v0.1/README.md)에 팀원 명세 v0.2를 반영했다(`d5e40d2`). 정규화 스냅샷·프로필·요청/결과 타입과 구조 스키마, Python 참조→Rust Native/WASM 동기 경계, SDK 결속·해시·자원 제한 계약, 소비자 타입 사례를 작성했다. 다중 후보 격자는 SDK 응답에서 구분하고 선택 후 하나만 전달한다. 명세 기반 새 인수 벡터 5개 묶음을 준비했으며 기존 SF0 동률 사례는 재사용한다. **SF1 커밋은 알고리즘·stub·제품 SDK·Native 실행부를 변경하지 않았다.**

검증: **v0.2 반영 변경 범위에 대해 사용자 실행 확인 2건 통과·0건 실패 — tsc 종료 코드 0, JSON 구문 확인 2파일 OK.** 명령은 계약 README에 있다. 이는 타입·구문 검사이며 실제 스키마 검증·탐지·자원 제한 실행은 후속 단계다. 팀원 Python 참조 코드·시험 파일·Rust 구현은 아직 미인수이며 공개 명세의 참조 시험 통과 표시는 팀원 보고로만 취급한다. SF1 계약 단계는 완료다. 에이전트는 검사·빌드·시험·RPC를 재실행하지 않았고 푸시는 하지 않는다.

### SF2 알고리즘 연결부·테스트 대체 모듈

2026-10-21, `feat/scam-filter`의 로컬 커밋 `70227b2`: [dambi-core::scam](../../crates/dambi-core/src/scam/mod.rs)에 Rust 타입·명시적 모듈 주입·입출력 검증·전용 오류 변환·JCS rulesHash·자원/기한 경계를 작성했다. 원자료 coverage를 보존하도록 SDK `AlgorithmInput`을 보완하고 등록 모드와 출력 모드 일치를 명시했다. 테스트 전용 고정 응답 stub과 경계 시험 **14개**를 작성했다. 실제 탐지 알고리즘·RPC/builder·CoreSession/WASM export·최종 정책 합성은 SF2에 포함하지 않았다. 푸시는 하지 않았다.

검증: **사용자 제공 실행 로그·화면 기준 완료 — Rust 경계 시험 14개 통과·0개 실패, WASM 대상 컴파일 검사 통과, 계약 타입 검사 종료 코드 0.** `59 filtered out`은 `scam::` 선택 범위 밖의 기존 시험이며 실패가 아니다. 실제 알고리즘 인수·협력적 작업량 준수·성능은 미확인이고, 이번 기한 검사는 동기 함수의 강제 중단이나 trap/OOM 격리를 보장하지 않는다. 기록 갱신·로컬 커밋을 위해 재시험·재빌드하지 않았다. 아래 명령은 재현용으로 보존한다.

```sh
cd /Users/spu/SDKdambi/DAMBI
cargo test --locked -p dambi-core --lib scam::
cargo check --locked -p dambi-core-wasm --target wasm32-unknown-unknown
yarn workspace @dambi/core exec tsc -p ../../contracts/scam-filter-v0.1/tsconfig.json
```

첫 명령은 새 경계 시험, 둘째는 기존 WASM bridge 의존 경로에서의 컴파일 호환성, 셋째는 변경된 연결 계약 타입을 확인한다. WASM 실행 검증이나 제품 산출물 재생성이 아니다. `tsc`는 성공 시 출력 없이 종료하므로 바로 `echo $?`로 0을 확인한다. 수정하지 않은 SF1 JSON·SF0 RPC·전체 SDK 시험은 재실행하지 않는다.

### SF3 Core 단일 실행 경로

2026-10-24, SF2 `70227b2` 이후 SF3 변경: Native·WASM·SDK에 `scamCalls`/별도 입력, 단일 평가·정책 합성, 계획별 설정·모듈 고정, 후보 선택, 기한·취소·늦은 응답 처리를 연결했다. 실제 알고리즘·RPC·서명 번들 수신은 포함하지 않는다. 정상 빌드는 고정 응답 모듈을 설치할 수 없으며, 회귀 시험만 별도 `scam-test-fixtures` WASM을 사용한다. **사용자 제공 실행 로그 기준 검증 완료 — Native session 12개, 기존 SDK check 8개, [SF3 통합 시험](../../packages/core/tests/scam.test.mjs) 9개로 총 29개 통과·0개 실패. 일반·테스트용 WASM 빌드 모두 성공.** 일반 빌드의 테스트 전용 별칭 `unused import` 경고는 남아 있으나 실패는 아니다. 검증된 기능 코드는 그대로 유지했고 기록·커밋을 위해 빌드·시험·RPC를 재실행하지 않았다.

SF3 시점의 제한: SF0 실제 ETH→HYANGNO 요청은 Decoder가 풀 측 WETH 경로를 전달하지 않아 `subject_unresolved`였다. 당시 연결 시험의 양성 경로는 명시적 합성·미서명 WETH→HYANGNO `swapExactTokensForTokens` 요청이다. 후속 대상 정보 전달 보완은 아래 SF4-1에서 별도로 추적하며, 실제 탐지 정확도는 팀원 모듈 인수 후 확인한다.

2026-10-25 SF3 후속 보완(`0b3efb1` 이후 신규 풀 판정·관련 시험 변경): 나이 기준 미만의 풀은 룰이 모두 clear여도 `insufficient + market_too_young`을 반환하도록 Native 합성을 수정했다. **사용자 실행 결과 기준 테스트용 WASM release 빌드 성공, 대상 시험 1개 통과·0개 실패.** 기존 candidate-grid 시험에서 신규 풀의 수동/자동 평가 일치, 정확한 나이와 검증된 하한의 등호 경계, 나이 미상, 신규 풀 경고 유지를 확인했다. 위 29개는 보완 전 별도 결과이며 이번에 재실행하지 않았다. 실제 알고리즘·RPC와 ETH 경로의 남은 제한은 그대로다. 아래는 통과한 변경 범위의 재현 명령이며 관련 변경이 없으면 반복하지 않는다.

```sh
cd /Users/spu/SDKdambi/DAMBI
wasm-pack build crates/dambi-core-wasm --target web --release --out-dir pkg-scam-test --out-name dambi_core --features scam-test-fixtures --locked &&
node --test --test-name-pattern="one frozen plan" packages/core/tests/scam.test.mjs
```

### SF4-1 실제 거래 대상 연결 보완

2026-10-25, `18ebbca` 이후 변경: Mapper가 신뢰된 `amm.swap.route`의 명시 값만 전달하도록 보완하고, GIWA 시험 Decoder에 calldata 기반 WETH→HYANGNO 단일 hop을 추가했다. 원래 native ETH 지출과 Core 대상 검증은 유지한다. 실제 원문 요청의 수동/자동 평가 일치, 경로 누락·풀/quote 불일치 거절, 잘못된 route 타입 거절·다른 live 값 기본값 보존을 관련 시험에 반영했다. **사용자 실행 로그 기준 Native runner·테스트용 WASM release 빌드 성공, Decoder 7개·SDK 스캠 회귀 11개로 총 18개 통과·0개 실패.** 기존 Native 테스트 전용 별칭의 `unused import` 경고는 남아 있으나 실패는 아니다. 실제 RPC·알고리즘·제품 Decoder 배포·LP 실연결은 미포함이다.

아래는 통과한 변경 범위의 재현 명령이며 관련 변경이 없으면 반복하지 않는다. 공통 Decoder 입력 변경의 영향 범위만 확인했고 기존 Core 전체 시험·SF0 RPC 확인은 반복하지 않았다.

```sh
cd /Users/spu/SDKdambi/DAMBI &&
cargo build --locked -p dambi-core --example fixture_runner &&
DAMBI_FIXTURE_BACKEND=native node --test fixtures/sdk/giwa-sf0/decoder.test.mjs &&
wasm-pack build crates/dambi-core-wasm --target web --release --out-dir pkg-scam-test --out-name dambi_core --features scam-test-fixtures --locked &&
node --test packages/core/tests/scam.test.mjs
```

### SF4-2 공통 RPC 기반과 기준 블록

2026-10-25, SF4-1 `193698f` 이후 신규 `scam-rpc.ts`·`scam-rpc-codec.ts`와 대응 시험 변경: 기존 HTTP 경계를 재사용하는 내부 raw 조회 배치를 추가했다. 체인·허용 factory·토큰 구성·`getPair` 검증, 하나의 기준 블록 공유, 명시적 과거 상태 조회, 로그 분할·동시성·제한된 재시도·시간/요청/바이트/로그 예산, 취소·늦은 응답 격리, head·기준·과거 근거 해시 재확인을 포함한다. 성공한 빈 로그와 실패한 블록 구간을 구분한다. **사용자 제공 실행 로그 기준 codec 5개·조회 배치 8개로 총 13개 통과·0개 실패, 취소·건너뜀 0개.** 실제 RPC는 조회하지 않았으며 정규화·관리자 이벤트 해석·SDK provider 조립·성능 확인은 SF4-3~SF4-5에 남긴다. 알고리즘이나 기존 정책 조회 경로는 변경하지 않았고 기록·커밋을 위한 재시험은 하지 않았다.

아래는 검증 범위의 재현 명령이며 관련 변경이 없으면 반복하지 않는다. 새 TypeScript 코드를 출력한 뒤 해당 시험 두 파일만 실행하며 Rust/WASM 재빌드는 필요 없다. 실패 구간은 아직 raw 블록 범위이며 실제 시각·coverage 변환은 다음 builder 단계에서 처리한다.

```sh
cd /Users/spu/SDKdambi/DAMBI &&
yarn workspace @dambi/core exec tsc -p tsconfig.build.json &&
node --test packages/core/tests/adapters/scam-rpc-codec.test.mjs packages/core/tests/adapters/scam-rpc.test.mjs
```

### SF4-3 풀 이력 정규화

2026-10-25, SF4-2 `d5973c7` 이후 신규 `scam-block-time.ts`·`scam-pool-history.ts`와 대응 시험 변경: 실제 인접 블록 헤더로 관측 시작 경계를 확인하고 과거 `getReserves` + 이후 Sync로 reserve 스냅샷을 구성한다. 블록 간격은 탐색 힌트로만 쓰고 헤더 조회 예산을 제한한다. 두 후보 격자는 한 원천 조회에서 만들며 정수 reserve·0을 보존하고 비격자 끝점을 추가하지 않는다. 결측은 다음 확인 Sync 직전까지 이어지고 두 history와 coverage에 같은 구간으로 남는다. decimals 조회 불가는 임의 값 없이 missing/unavailable이다. **사용자 제공 실행 결과 기준 시각 경계 5개·이력 정규화 8개로 총 13개 통과·0개 실패, 취소·건너뜀 0개.** 원천 RPC·실제 알고리즘은 실행하지 않았다. 저장 GIWA Sync 한 건은 원문 재생하고 주변 seed·헤더는 합성 응답임을 시험에 명시했다. 기록·커밋을 위한 재시험은 하지 않았다.

역산용 Swap/Mint/Burn 조회는 추가하지 않았다. 과거 시작 상태를 얻지 못하면 첫 확인 Sync 전까지 누락이며, 정확한 생성 근거 없이 warm-up 완료로 승격하지 않는다. 풀 생성 나이·관리자 이벤트는 SF4-4, 공개 provider 연결·실측은 SF4-5에 남는다. 다음은 검증 범위의 재현 명령이며 관련 변경이 없으면 반복하지 않는다. 해당 TypeScript 출력과 시험 두 파일만 실행하고 Rust/WASM 재빌드는 필요 없다.

```sh
cd /Users/spu/SDKdambi/DAMBI &&
yarn workspace @dambi/core exec tsc -p tsconfig.build.json &&
node --test packages/core/tests/adapters/scam-block-time.test.mjs packages/core/tests/adapters/scam-pool-history.test.mjs
```

### SF4-4 풀 나이·관리자 이벤트

2026-10-25, SF4-3 `0f92f2e` 이후 신규 `scam-profile-codec.ts`·`scam-token-profile.ts`와 대응 시험 변경: 검증된 factory의 `PairCreated`와 실제 헤더로 풀 생성 나이를 구성하고, 재생성 불가가 확인된 설정이 있을 때만 과거 코드 존재로 나이 하한을 인정한다. 첫 Mint를 생성 시점으로 쓰지 않는다. 나이 검색의 로컬 한도는 `age_unknown`, 배치 전체 자원 한도·취소·timeout·reorg는 실패로 유지한다. `maxAgeSearchCalls`는 논리적 헤더·코드·로그 검색 횟수이며 분할 조회·재시도 등 실제 요청은 기존 `maxRequests`로 제한한다.

관리자 이벤트 5종은 신뢰된 대상·ABI·지원 종류·블록 구간 설정이 있을 때만 정규화한다. 성공한 빈 로그, 부분 누락, 미지원 범위를 구분하고 별개 로그의 같은 시각·종류는 보존한다. 현재 계약은 종류별 coverage가 없으므로 요청한 종류 중 미지원이 있으면 전체 이벤트 창을 missing/unavailable로 남긴다. **TS7053 타입 추론 오류 수정 후 사용자 재실행 결과 기준 codec 5개·profile 10개로 총 15개 통과·0개 실패, 취소·건너뜀 0개.** 저장된 GIWA `PairCreated` 한 건은 원문 재생하며 주변 헤더·코드·대상 검증 응답·지원 설정은 합성임을 명시했다. 실제 RPC·알고리즘은 실행하지 않았고 GIWA 관리자 이벤트·재생성 불가 지원을 확정하지 않았다. 공개 provider 연결·배포별 지원 설정·실측은 SF4-5에 남긴다. 기록·커밋을 위한 재시험은 하지 않았다.

아래는 통과한 변경 범위의 재현 명령이며 관련 변경이 없으면 반복하지 않는다. 해당 TypeScript 출력과 시험 두 파일만 확인하고 기존 SF4-2~SF4-3 시험이나 Rust/WASM 재빌드는 요구하지 않는다.

```sh
cd /Users/spu/SDKdambi/DAMBI &&
yarn workspace @dambi/core exec tsc -p tsconfig.build.json &&
node --test packages/core/tests/adapters/scam-profile-codec.test.mjs packages/core/tests/adapters/scam-token-profile.test.mjs
```

### SF4-5 SDK 통합·데이터 경로 측정

SF4-4 `b832caa` 이후 변경: 공개 `createScamFactProvider`가 기존 정책 provider를 감싸 별도 스캠 batch만 실제 RPC·두 builder로 처리한다. 대상별 history/profile은 같은 기준 블록을 쓰고 최종 해시 검증 후 공개한다. 다중 그룹의 전체 기한·입출력 크기를 제한하며 캐시는 넣지 않았다. 명시적인 `ScamDataError`만 스캠 경로에서 사유를 보존하고 정책 조회와 일반 오류·취소 처리는 유지한다. 성공·부분 완료·실패 모두 계측하며 콜백 오류와 늦은 응답이 결과를 바꾸지 않는다. `receivedBytes`는 완료된 응답 본문 기준이며 네트워크 전체 전송량이 아니다.

**요청 속도 제어·로그 시각·비용 사전 계산 보완까지 사용자 실행 결과: 아래 어댑터 시험 64개 통과·0개 실패, 취소·건너뜀 0개.** SDK 통합·수명주기 6개는 앞선 연결 단계에서 통과했으며 이번에 재실행하지 않았다. 시험 원천 응답은 합성이며 실제 정규화 경로를 실행하고, 해당 SDK 통합 시험의 Core 분석은 명시적 stub을 사용한다. 에이전트는 RPC·빌드·시험을 실행하지 않았으며 기록을 위한 재시험도 하지 않는다. 이번 단계에서 실제 탐지 정확도, 제품 번들·GIWA 관리자 지원·재생성 불가를 검증했다고 표시하지 않는다.

아래는 요청 간격·재시도 및 로그 시각·비용 사전 계산 보완의 검증 명령이다. 공유 시간 인덱스의 profile 회귀를 포함하며 Rust/WASM은 재빌드하지 않는다.

```sh
cd /Users/spu/SDKdambi/DAMBI &&
yarn workspace @dambi/core exec tsc -p tsconfig.build.json &&
yarn workspace @dambi/core exec tsc -p tsconfig.consumer.json &&
node --test \
  packages/core/tests/adapters/scam-rpc-codec.test.mjs \
  packages/core/tests/adapters/scam-rpc.test.mjs \
  packages/core/tests/adapters/scam-block-time.test.mjs \
  packages/core/tests/adapters/scam-pool-history.test.mjs \
  packages/core/tests/adapters/scam-token-profile.test.mjs \
  packages/core/tests/adapters/scam-fact-provider.test.mjs \
  packages/core/tests/adapters/scam-data-probe.test.mjs
```

사용자의 실제 조회: GIWA Sepolia 대표 풀 1개, 24시간+warm-up 1시간, 캐시 없음. 첫 2,500ms 실행은 timeout(2,504.44ms·16요청), 진단용 15,000ms 실행은 data_missing(7,897.38ms·123요청)이었다. 진단 보완 후 15,000ms 실행은 **pool_history의 eth_getBlockByNumber에서 HTTP 429, 2번째 시도까지 실패**했다(11,971.31ms·200요청·재시도 1회·완료 응답 본문 3,750,422바이트·로그 구간 착수 9회·실패로 확정된 구간 0회). 세 실행 모두 반환 결과는 없었다. `logChunks`는 완료 수가 아니며, 마지막 결과가 앞선 두 실패 원인까지 증명하거나 200회가 서버의 정확한 한도임을 뜻하지 않는다.

후속 요청 속도 제어: source 내 배치·재시도 간 요청 간격과 공유 rate-limit cooldown, 기한 내 지수 backoff·429 Retry-After 처리를 추가했다. 프로브 기본은 간격 100ms·재시도 base 1,000ms/cap 8,000ms이며 최대 재시도 1회·조회 범위·자원 상한·제품 시간 제한은 유지한다. 사용자 후속 60,000ms 실행은 **pool_history/block_header의 내부 maxRequests=512에서 resource_limit**으로 종료됐다(56,601.39ms·512요청·재시도 0·7,175,224바이트·logChunks 9·failedChunks 0·반환 결과 없음). 이번 실행에서 429는 보고되지 않았지만, cold 이력 수집과 최종 재확인 비용은 해소되지 않았다.

2026-10-26 보완: optional `blockTimestamp`를 임시 스냅샷에 사용하되 반환 전 실제 헤더의 해시·시각을 모두 대조하고, 누락 시 기존 헤더 조회를 유지한다. 로그 수집 직후 고유 블록·추가 헤더·최종 검증의 요청/최소 pacing 비용을 계산해 명백한 예산 부족은 대량 조회 전에 종료한다. 프로브는 raw 요청 상한과 builder 헤더 조회 상한을 구분해 표시한다.

최신 사용자 실측(60초 제한)은 **4,219.68ms·21요청 후 pool_history/preflight의 resource_limit**으로 종료됐다. 로그의 고유 블록 2,498개 모두 시각이 있어 추가 시각 헤더 조회는 0회였지만, 최종 재확인은 2,502회로 남은 요청 예산 491회를 초과했다. 최소 요청 간격 비용도 250,100ms로 남은 55,782ms를 초과했다. 반환 결과는 없으며 사전 중단은 정상 작동했으나 이력 조회 비용 문제는 남아 있다. **SF4-5는 미완료이며 이후 어댑터 이력 검증 개선 대상으로 넘긴다.** 512회 한도·24시간+warm-up 범위는 유지한다. 미지원 나이·관리자 설정의 `partial`, 확장 환경과 Node의 차이, 프로브의 알고리즘 미포함 제한은 유지하며 제품의 2.5초 성능과 단일 완료·다중 대상 실측은 미검증이다.

### AH1-1 — 어댑터 검증 계약·결과 근거 연결

`07eb4f4` 이후 AH1-1 변경: provider의 불변 검증 설정, 메서드별 `verification` 근거, Rust wrapper 검증과 최종 binding 전달을 추가했다. 기존 응답은 `legacy_unspecified`로 구분하며 신규 미구현 모드는 거부한다. metadata도 결과 크기 제한에 포함한다. **사용자 실행 확인: TypeScript 빌드·소비자 타입 검사와 시험용 WASM 빌드 성공, Rust 18개·RPC/provider 29개·SDK/WASM 통합 15개 — 합계 62개 통과·0개 실패.** 실행 대상의 취소·건너뜀은 없으며 Rust의 무관 시험 59개는 필터 제외됐다. unused import와 wasm-pack 패키지 정보·업데이트 안내는 비차단 경고로 남는다. 기존 전수 헤더 대조와 요청 수는 그대로여서 SF4-5 조회 비용 문제는 남아 있다. live RPC는 이번 검증 범위가 아니다.

### AH1-2 — 최종 검증 대상·비용 계산 분리

`5a2890e` 이후 변경: 블록별 근거 역할을 합치고 공통 selector로 중간 preflight와 최종 대조 목록을 만든다. 수집 종료 후 profile 등에서 추가된 근거까지 포함해 예산을 다시 확인하며, 확정한 목록은 변경하지 않고 기준 블록을 마지막에 대조한다. 역할 중복·수집 종료·후속 근거의 예산 반영 회귀 시험을 추가했다. **사용자 실행 확인: 어댑터 시험 50개 통과·0개 실패, 취소·건너뜀 0개.** 기본 전수 대조와 요청 수는 유지하므로 이 단계만으로 SF4-5 조회 비용 문제가 해결되지는 않는다.

### AH2 — 명시적 RPC 신뢰 모드

`687ed17` 이후 변경: 선택 설정 `rpc_anchor`에서 로그 전용 블록의 최종 헤더 대조만 생략하며, 실제 조회 헤더·상태 기준·head/reference와 전체 수집 시각의 순서 검사는 유지한다. probe에 모드 선택과 수행 metadata 출력을 추가했다. **사용자 시험 확인: 최초 58개 통과 후 probe 문자열 오탐 조건을 수정했고, 실패했던 1개 재시험도 통과했다(총 59개 사례 확인, 남은 실패 0개).** 재시험의 취소·건너뜀은 없다.

첫 cold 실측: GIWA Sepolia 풀 1개, 24시간+warm-up 1시간, 10초/60초 그리드, 캐시 없음, `rpc_anchor + number_recheck`, 60초 진단 제한. **5,494.53ms·29요청·재시도 0·실패/timeout 0, outcome=partial**로 Fact를 반환했다. 기준 블록은 39,622,306이며, 로그 블록 2,254개 모두 시각이 있고 최종 대조는 6회였다. 수신 1,457,020바이트·결과 1,410,134바이트, history는 결측/미지원 0과 snapshot 9,000/1,500개다. factory/admin capability가 모두 0이라 profile은 나이 unknown·관리자 구간 결측 1·미지원 필드 1이다. 관리자 이벤트 0건을 부재 확인으로 해석하지 않는다. AH2 구현·조회 경로는 확인했으며 기본 전수 대조·자원 상한은 유지한다. 이번 5.49초는 제품 2.5초 목표를 충족하지 못했고 알고리즘·확장 실행·SF4-5 전체 완료는 아직 검증되지 않았다. 앞선 전수 모드 실측과 관측 구간·로그 수가 달라 정밀 속도 비교로 취급하지 않는다.

### AH4 — 사전 준비·원자료 재사용 및 결과 복사 비용 개선

검증된 AH2 변경에 이어 bounded 원자료 저장소, `prepare()`의 독립 시간 예산, 새 fetch의 차집합 조회·원관측 시각 보존·generation 무효화와 JSON 비복사 크기 검사를 추가했다. **사용자 실행 확인: 영향 범위 시험 78개 통과·실패/취소/건너뜀 0개.**

준비 후 첫 실측: GIWA Sepolia 풀 1개, 24시간+warm-up 1시간, 10초/60초 그리드, `rpc_anchor + number_recheck`, 요청 간격 100ms. 준비는 **4,402.92ms·29요청·로그 9청크·partial**, 다음 조회는 **2,326.89ms·23요청·로그 1청크·partial**, 재시도/실패/timeout은 모두 0이었다. 수신 바이트는 준비 971,909·조회 37,544이며, 조회 기준 블록은 39,647,949다. history는 실제 `interval_cache` 재사용·결측/미지원 0·snapshot 9,000/1,500개이고, profile은 새 조회(`reuse=none`)이나 capability 미설정으로 나이 unknown·관리자 구간 결측 1·미지원 필드 1이다. 관리자 이벤트 0건을 부재 확인으로 해석하지 않는다. **단발 데이터 조회는 2,500ms 안에 완료했으며 여유는 약 173ms다.** `allAttemptsCompleteWithinBudget=false`는 이번 결과가 완전 지원 성공이 아닌 partial이기 때문이다. AH4 기능 검증은 통과했으나 반복 성능·실제 확장/호스트 연결·알고리즘과 Core를 포함한 서명 직전 전체 2.5초는 미확인이다.

### AH5-1 — 준비 후 SDK 통합·전체 check 시간 측정

`7e341d7` 이후 변경: 실제 provider→Runtime→Rust/WASM 경로의 준비 후 새 plan/manual/check 근거, 재검증 reorg·Runtime timeout의 Cedar deny/warn 보존, 최종 recheck 중 abort/dispose를 확인하는 통합 시험 3개를 추가했다. 호스트 예제의 `checkWithTiming()`은 전체 check의 반환·거절 시간을 별도로 측정하며 기존 판정과 오류를 유지한다. **사용자 실행 확인: 측정·observer 격리 3개와 SDK 통합 3개, 합계 6개 통과·실패/취소/건너뜀 0개.** 합성 RPC·명시적 stub 경로의 `checkDurationMs`는 11.03ms였으며 SDK 측정 연결만 확인한다. 실제 알고리즘/확장/전체 2.5초 성능은 미확인이다. production Core/Rust·WASM 계약과 기존 deadline은 변경하지 않았다.

### AH5-2 — 연속 실측·실제 호스트 확인

`4831833` 이후 측정 스크립트 변경: 요청 대상과 일치하는 기준 블록의 번호·해시·시각을 남기고, 바로 이전에 완료된 조회와의 관계를 실제 캐시 재사용 여부와 구분한다. 첫 조회 및 실패·누락 뒤의 비교는 `unknown`이다. **사용자 실행 확인: probe 회귀 시험 10개 통과·실패/취소/건너뜀 0개.**

GIWA Sepolia 풀 1개, 24시간+warm-up 1시간, `rpc_anchor + number_recheck`, 준비 4,187.60ms 후 연속 조회는 **2,363.36 / 2,332.80 / 2,030.90ms**, 모두 2,500ms 안에 partial로 반환했다. 요청은 23/23/20회, 로그 청크는 1/1/0개, 재시도·실패·timeout은 0이다. 기준 블록 39,650,519→39,650,521→39,650,521에서 `unknown→advanced→same`과 세 번의 history `interval_cache` 재사용을 확인했다. history 결측/미지원은 0, profile은 capability 미설정으로 나이 unknown·관리자 구간 결측 1·미지원 필드 1이다. 따라서 완전 성공 0·부분 완료 3이며 `allAttemptsCompleteWithinBudget=false`는 시간 초과가 아닌 지원 범위 부족을 반영한다. 최소 여유는 약 137ms이고, 3회 결과를 운영 p95로 확정하지 않는다. 기존 cold·단발 측정과 AH5-1 검증은 재사용한다. 실제 확장 Service Worker의 메모리 재사용·재시작과 실제 알고리즘을 포함한 전체 2.5초 달성은 미확인이다.

`47ffe5b` 이후: 기존 probe를 브라우저 공통 세션으로 추출하고 개발용 SW 콘솔 진입점을 추가했다. 동일 provider의 별도 준비·조회, 중복 설치/동시 실행 차단, 반환 기록 격리와 새 세션을 확인하는 시험을 추가했다. **사용자 실행 확인: probe 시험 13개 통과·실패/취소/건너뜀 0개, 진단 번들 생성 성공.**

실제 Dambi 0.2.3 Service Worker(`e0e273a8-b0fe-4a8e-870a-b876b094a8fd`)에서 준비는 4,401.30ms·29요청·재시도 0·partial, 후속 조회는 **2,308.90 / 2,064.40 / 2,329.40ms**로 모두 2,500ms 안에 partial로 반환했다. 요청 23/20/23회·실패/timeout/재시도 0이다. 기준 블록 39,652,529→39,652,529→39,652,533에서 `unknown→same→advanced`, history는 세 번 모두 `interval_cache`·결측/미지원 0이다. profile은 `reuse=none`·관리자 구간 결측 1·미지원 필드 1이며 미설정 capability에 따른 partial은 유지한다. 최소 여유 약 171ms는 데이터 조회만의 관측값이고 운영 p95나 전체 분석 2.5초 달성을 증명하지 않는다.

확장 재시작 절차 후 새 SW 세션 `4aad31a3-2434-4944-9bb6-093ed3faed68`에서 `prepared=false`, **4,311.30ms·29요청·partial**을 확인했다. 기준 블록 39,653,927의 history는 `reuse=none`, 결측/미지원 0, snapshot 9,000/1,500개다. 사전 준비 없는 조회는 명시한 60초 진단 한도이며 준비 후 2.5초 성능에 합산하지 않는다. **AH5-2의 Node/SW 데이터 경로·재사용·재시작 확인 완료.** 자연 idle 종료나 production 거래 연결·완전 지원·실제 알고리즘 포함 전체 2.5초는 검증하지 않았다. SF5 연결 시 worker 재시작 후 사전 준비를 다시 해야 한다는 메모리 수명 조건을 인계한다. 실제 절차는 [Core README](../../packages/core/README.md)에 둔다.

## SF5-1 — 서명 스캠 번들 발행·설치·독립 갱신

`1bd37ca` 이후 변경: 로컬 발행기 → 독립 Registry API/HTTP source → Runtime → Native/WASM 검증·원자적 설치를 연결했다. 별도 역할 키·scope·유효기간·sequence·호환성 검사, 실패한 갱신의 정책/기존 스캠 상태 보존, 계획별 snapshot 고정과 취소를 다룬다. **SF5-1 구현·사용자 검증 완료.** 사용자 제공 로그에서 production/시험용 WASM 빌드 성공, SDK HTTP·서명 번들 통합 19개, 기존 스캠 회귀 18개, 발행기 4개, Registry API 59개 사례를 확인했다. **확인한 시험 합계 100개·남은 실패 0개**이며 첨부에서 생략된 Native 시험 개별 건수는 합산하지 않았다. API 최초 58개 통과 후 불변 sequence의 미발행 404 기대값을 기존 `no-store` 규칙에 맞췄고, 해당 1개 재시험도 통과했다. 재시험의 31개 skipped는 이름 필터로 제외한 사례다. 운영 키 생성·서비스 배포·실제 알고리즘 연결은 실행하지 않았으며 SF5-2 화면 연결과 SF6 전체 분석 성능 검증은 남아 있다. 사용법은 [Core README](../../packages/core/README.md#signed-scam-filter-bundles-sf5-1-development)에 둔다.

## SF5-2 — 확장 서명 전 최소 표시

SF5-1 로컬 커밋 `d192866` 후 SF5-2 변경 범위: 명시적인 로컬 시연 설정으로 기존 정책 엔진과 SDK 검사를 병행하고, 별도 세션 저장을 통해 서명 전 카드에 상태·기준 블록·규칙 근거·누락·검사 범위를 표시한다. 기존 차단·취소를 보존하고 무설정 호스트는 기존 흐름을 유지한다. classic MV3 Service Worker 소비를 위해 SDK의 generated JS를 정적으로 번들링하고 WASM 초기화는 지연한다. **사용자 자동 시험 검증 완료: 중복 제외 84개 통과·남은 실패 0개(오케스트레이터 57·확인 화면 8·카드 9·Worker 번들 1·호스트 9). 개발용 확장 빌드도 pages·Service Worker·dashboard 모두 성공했다.** 운영용 `REGISTRY_BASE_URL` 미설정으로 중단됐던 빌드 안내를 기존 개발용 일회성 경로로 정정했다. 산출물에 legacy/Core WASM 두 파일과 확인 화면·대시보드가 포함됐고, Vite 경고의 `picture/dambi-glyph-navy.png`도 실제 출력 폴더에 있다. chunk 크기 경고는 남는다. 에이전트는 빌드·시험·RPC를 실행하지 않았다. 로컬 시연 설정 연결·실제 서명 전 화면 확인, 실제 알고리즘 인수 및 전체 검사 2.5초 달성은 미검증이다. 실행·설정 절차는 [로컬 시연 안내](../../browser-extension/docs/scam-filter-local-demo.md)에 둔다.

CI 연결 보완 `5a3fc4e`의 사용자 회귀 시험은 **16개 통과·0개 실패**다. [PR #18 첫 CI](https://github.com/errkat4up/DAMBI/actions/runs/40298110918)는 의존성 workflow를 합쳐 **6개 성공·4개 실패·1개 건너뜀**이었다. 원인은 격리 Cargo workspace의 `js-sys` 누락과 공유 Rust 10개 파일의 포맷 차이이며, extension 실패·Core consumer 건너뜀은 Core 산출물 미생성에 따른 후속 중단이다. 해당 의존성·포맷을 보완하고 상속 의존성 회귀 시험 1개와 `io::Error::other` 정리를 추가했다. 후속 Clippy 지적도 조건식 조기 반환, 세션 내부 `Rc`, `Box<Subject>`, 명명된 타입·lexical scope·불필요한 복사 제거로 수정했으며 경고를 비활성화하지 않았다. **2026-10-26 사용자 재실행 보고에서 SDK 격리 검증 완료 메시지를 확인했다(Native·WASM·선택 Decoder 생성·raw pool parity·types/runtime/check/adapters).** 안내한 `Clippy && scam 경계 시험 && 격리 검증` 명령 기준 앞선 단계도 성공해야 마지막 메시지에 도달하며, 생략된 중간 시험 건수는 합산하지 않는다. **원격 CI 재검증은 아직 대기 중**이며 로컬 성공을 전체 GitHub Actions 성공으로 해석하지 않는다.

## Scam Filter — 알고리즘 0.2.0 소스 인수

2026-10-26, `56a3b5d`·`093e26d`의 알고리즘 변경을 `8d979b4`에서 로컬 SDK 작업과 병합했다. 룰별 사전 이력, `window_drop` 계산 수정, `history_unverified`, 알고리즘 버전 `0.2.0`과 경계 시험을 포함한다. 해당 병합 상태에서 `cargo test -p scam-filter --locked --offline` 실행 결과 **17 passed / 0 failed**(contract 15, reference 2). 실제 Core v2 조립·블록 단위 입력 전환·Native/WASM 소비 및 전체 경로 검증은 남아 있으며 SF6의 사용자 요청 대기를 유지한다. 이번 문서 갱신에서는 시험을 재실행하지 않았다.

## SF6-1 — 실제 알고리즘 SDK 연결

2026-10-30, `b3c8b2e` 이후 작업 트리 변경: `scam-filter@0.2.0`의 Native/WASM 어댑터, 서명 번들의 정확한 구현 선택, 숫자 계약 2·`history_unverified`, `dambi-v2/2` 블록 변경점·경계 값·half-open 누락 구간과 룰별 사전 이력을 연결했다. 실제 라이브러리의 사건 수·근거 형식과 자원 초과를 SDK 검증기에 맞추고, 대표 Native/production WASM 사례·기존 provider 회귀 및 격리 소스 의존성을 보완했다. **사용자 실행 로그 기준 SF6-1 연결·회귀 검증 통과: SDK/어댑터 36개, 기존 스캠 회귀 18개, 발행기 5개, 카드 9개로 확인한 합계 68개·실패 0개.** 격리 SDK 검증도 Native·WASM·선택 Decoder 생성·raw pool parity·types/runtime/check/adapters 및 tarball 생성까지 성공했다. 생략된 Native 개별 건수와 격리 경로에서 반복 실행한 시험은 합산하지 않는다. 안내한 `&&` 명령 순서대로 실행했다면 앞선 Clippy·빌드·계약 타입 검사도 통과한 결과다. 카드 시험의 `--localstorage-file` 경고는 비차단으로 남는다. 기록 반영을 위한 재빌드·재시험·커밋·푸시는 하지 않았다. 서비스/시연 설정은 별도 개발 중이며 SF5-2 실제 화면, SF6-2 실제 데이터·전체 지연시간, SF6-3 독립 소비자/CI 확인·최종 MVP 판정과 실제 LP 지원은 남아 있다. 격리 소스 검증·tarball 생성을 외부 소비자 설치·브라우저 검증 완료로 간주하지 않는다.

아래는 통과한 변경 범위의 재현 명령이다. 관련 코드 변경·실패·새로운 우려가 없으면 반복하지 않는다. Rust/WASM·TS 계약이 함께 바뀌었으므로 재검증할 때는 동일 소스의 산출물을 사용한다.

```sh
cd /Users/spu/SDKdambi/DAMBI
cargo test --locked -p dambi-core --lib --test session &&
cargo clippy --locked -p dambi-core --all-targets --all-features -- -D warnings &&
yarn core:build &&
yarn workspace @dambi/core exec tsc -p ../../contracts/scam-filter-v0.1/tsconfig.json &&
node --test packages/core/tests/scam-bundle.test.mjs packages/core/tests/adapters/scam-pool-history.test.mjs packages/core/tests/adapters/scam-token-profile.test.mjs packages/core/tests/adapters/scam-fact-provider.test.mjs
```

기존 stub 연결·발행 계약·카드의 영향 범위도 위 로그에서 통과했다. `yarn sdk:verify:isolated` 로컬 실행은 완료했으며, 원격 CI·독립 소비자 결과는 별도로 확인한다.

```sh
cd /Users/spu/SDKdambi/DAMBI
wasm-pack build crates/dambi-core-wasm --target web --release --out-dir pkg-scam-test --out-name dambi_core --features scam-test-fixtures --locked &&
node --test packages/core/tests/scam.test.mjs &&
npm --prefix registryV2 run test:scam-publisher &&
yarn --cwd browser-extension test frontend/confirm/scam-card.test.ts
```

## SF6-2 — 실제 환경·전체 검사 측정 준비

2026-10-30, 검증된 SF6-1 변경을 로컬 `314c057`에 커밋한 뒤 진행했다(푸시 없음). 기존 RPC probe의 예산·계측·캐시를 재사용해 실제 `Core.check()`·production WASM·알고리즘을 측정하는 `scam-analysis-probe.mjs`와 회귀 시험을 작성했다. 로컬 테스트 서명 번들·저장된 요청을 사용하며, 실제 번들 HTTP/확장 화면과 초기화·사전 준비 시간은 검사 지연에서 구분한다. 불완전한 경고·나이 미상·stub을 성공으로 집계하지 않고 대상 불일치는 RPC 전에 거절한다. 공개 `AlgorithmCapabilities.outputContractVersion`에 남아 있던 타입 값 1도 2로 정정했다. **사용자 실행 로그 기준 측정기 회귀 시험 18개 통과·0개 실패.** 첫 무캐시 실측은 GIWA 풀 1개·rpc_anchor·관측 24시간+사전 이력 24시간·2,500ms 제한에서 3회 모두 pool_history 수집 중 timeout이었다(2,557.30 / 2,512.24 / 2,517.71ms). 요청 18/24/20회·재시도 0이며 반환 Fact와 실제 알고리즘 결과는 모두 0개다. SDK는 3회 모두 insufficient를 반환했으므로 report의 partial=3/failed=0은 검사 성공을 뜻하지 않는다. 이 무캐시 실행은 2.5초 목표에 미달했고 알고리즘 분석까지 도달하지 못했다. 다음 준비 후 측정의 설정 점검에서 기존 캐시 상한 100,000블록이 1초 간격 48시간 범위를 저장하지 못함을 확인해, 분석 probe의 기본값을 200,000블록으로 보완하고 명시적 상한 옵션·범위 저장 회귀 사례를 추가했다. 이번 실측은 cache=null이므로 이 상한이 관측된 timeout의 원인은 아니다. **사용자 재실행에서 보완한 대상 시험 1개 통과·0개 실패**를 확인했다(앞선 18개와 중복되는 사례로 추가 합산하지 않음). 기한·관측 범위·알고리즘 예산은 완화하지 않았다. SF6-2의 실제 화면·최종 지연시간·지원 범위 판정은 남는다. 실행 명령과 설정은 [Core README](../../packages/core/README.md#real-algorithm-sdk-measurement-sf6-2-development)에 둔다.

준비 후 실제 분석: 동일 GIWA 풀 1개·48시간 입력·rpc_anchor에서 초기화 98.45ms, 사전 준비 **4,336.60ms·34요청·18로그 청크·partial**, 이어 SDK check **2,039.26 / 1,884.56 / 1,931.61ms**, 세 번 모두 2,500ms 안에 반환했다. 실제 모듈 `0.2.0`/계약 2가 세 번 모두 실행됐고 timeout·재시도·실패 청크는 0이다. history는 매번 `interval_cache`·1,066점·결측/미지원 0, 기준 블록은 40,003,972→40,003,974→40,003,976으로 전진했다. R1은 23/3으로 fired, R2는 1/3으로 clear이며 두 룰 모두 초기 상태·warm-up 충족/coverage 10000으로 반환됐다. 다만 factory capability 미설정으로 나이 unknown이라 **warn + age_unknown, partialWarnings=3, 완전 분석 성공=0**을 유지한다. 준비 시간은 검사 지연에 포함되지 않는다. 이는 단일 대상·준비된 캐시의 3회 SDK 관측이며 운영 p95, 다중 대상, 실제 서비스/확장 화면 성능이나 탐지 정확도 인증을 뜻하지 않는다. 다음은 검증된 나이 근거 연결과 남은 실제 호스트·지원 범위 확인이다. 이 기록 갱신으로 시험·RPC·빌드·커밋·푸시를 재실행하지 않았다.

## 번들 B1-1 — Universal Router

2026-10-12, `main 7387536` 이후 B1-1 변경 검증: **Native 원문 2개 시험과 패키지 WASM 3개 시험 통과, 최종 WASM 로그 3 통과·0 실패.** 저장된 snapshot은 801개이며 기존 799개 내용 보존·UR 2개 추가·digest/bytes 일치를 확인했다. source-context 제외 30,484개와 Aave 거절 3개는 유지한다. 별도 `decoder_snapshot` target의 전체 결과는 공유되지 않았다. 대표 UR 경로의 편입·검증을 마쳤으며 다음은 B1-2 Aave다.

아래는 관련 설치 회귀와 두 execute selector의 V3 수령인 정책·V4 primary/alternative ABI를 확인하는 명령이다. alternatives 제거 대조군도 포함한다. 이미 통과한 UR 사례는 관련 변경이 없으면 반복하지 않는다.

```sh
cargo test --locked -p dambi-core --test decoder_snapshot --test universal_router
```

현재 Mapper의 pool/slippage·LiveField 기본값은 실제 관측 데이터가 아니다. V3는 calldata 수령인 정책을, V4는 토큰·수량·대안 ABI 연결을 검사한다. V4 swap의 수령인은 manifest의 `$tx.from`이며 최종 TAKE/SETTLE 수령인이나 EVM 실행 성공을 검증하지 않는다.

아래 명령은 재현용이다. 수정한 Native runner·WASM을 빌드하고, 기존 799개를 보존하며 UR 2개를 추가한다. 증분 생성은 전체 후보가 Core 설치 검증을 통과해야 저장하며, 실패 항목을 제외하고 성공 처리하지 않는다. 이어 새 snapshot만 패키징한 뒤 관련 WASM 시험 3개를 실행한다. 이미 통과했으므로 관련 변경이 없으면 반복하지 않는다.

```sh
cargo build --locked -p dambi-core --example session_runner &&
npm run core:build &&
npm --prefix registryV2 run build:decoder-snapshot -- \
  --add-manifest manifests/uniswap/universal-router/execute-v2@1.0.0.json \
  --add-manifest manifests/uniswap/universal-router/execute-v2-no-deadline@1.0.0.json &&
node scripts/sdk/build-decoders.mjs &&
node --test --test-name-pattern="packaged" packages/core/tests/runtime.test.mjs
```

새 시험은 두 selector의 V3 self/other·V4 primary/alternative 판정을 WASM `check()`와 Native 사이에서 비교하고, 손상된 nested ABI가 digest를 다시 고정해도 거절되는지 확인한다. 이 패키지 회귀 입력은 SDK 격리 source 목록에도 추가했다. Registry 원문을 직접 포함하는 Native target과 원본부터의 snapshot 생성 격리는 B3에 남는다. B1-2 Aave로 이어간다.

## 번들 B1-2 — Aave

2026-10-12, Native 변경 커밋 `ec5f2d0`: Aave 3개 `array_emit.body` 선언 교정, Umbrella `restake`의 모델·Cedar 전달 및 BatchHelper venue 구분. **사용자 로그 기준 Native 5개 통과·0 실패**(Governance 3개·Umbrella 2개). 별도 모델·Cedar 단위 시험 4개의 로그는 공유되지 않았다. 후속 패키지 검증도 **4개 통과·0 실패**(기존 설치 1개·Aave WASM 3개)했다. 저장된 snapshot은 기존 801개를 보존한 804개이며 Core 거절 0개·source-context 제외 30,484개를 확인했다. 격리 source 목록에 Aave 입력을 포함했으며 원본부터의 생성 격리는 B3에 남는다. 아래 Native 명령은 재현용이며 통과한 시험은 관련 변경이 없으면 반복하지 않는다.

```sh
cargo test --locked -p policy-engine --lib lowering_v2::staking::claim_rewards::tests &&
cargo test --locked -p dambi-core --test aave_governance --test aave_umbrella
```

첫 명령은 기존 Curve 호환성과 `restake`/helper 모델·Cedar 연결 4개, 다음 명령은 Governance 3개·Umbrella 2개 시험이다. 배열 순서·U256 정밀도, 단일 tuple의 reward 목록, `false/true` 정책 전달, 빈 배열·잘못된 calldata를 확인한다. 재예치 조건을 구분하는 정책은 시험 전용이며 Day-1에는 추가하지 않는다. Governance의 Day-1 `allow`는 대응 정책이 없는 경로의 판정으로, 거버넌스 안전성 검증을 뜻하지 않는다.

[Aave 계약 소스](https://github.com/aave-dao/aave-umbrella/blob/main/src/contracts/helpers/UmbrellaBatchHelper.sol)의 `claimRewardsPermit`·`_claimRewardsPermit`·`_depositToStake`를 기준으로 재예치 요청과 최종 beneficiary를 표현했다. 실제 permit 유효성·재예치 가능 경로·수령 수량·실행 성공은 이 디코딩 시험의 범위가 아니다. 선택한 Aave 경로의 Native/WASM 검증·snapshot 편입은 완료했다.

아래 패키지 편입·WASM 검증 명령은 통과한 실행의 재현용이다. 관련 변경이 없으면 반복하지 않는다. 새 Native runner·WASM을 빌드한 뒤 기존 생성기의 엄격한 증분 추가를 사용한다. 전체 후보가 설치 검증을 통과해야 저장되며 기존 번들을 빼지 않는다. 새 artifact를 패키징한 다음 기존 snapshot 설치 시험 1개와 Aave 시험 3개를 실행한다. 결과는 위 기록과 같다.

```sh
cargo build --locked -p dambi-core --example session_runner &&
npm run core:build &&
npm --prefix registryV2 run build:decoder-snapshot -- \
  --add-manifest manifests/aave/governance/core-redeemCancellationFee@1.0.0.json \
  --add-manifest manifests/aave/governance/core-updateRepresentativesForChain@1.0.0.json \
  --add-manifest manifests/aave/umbrella/batch-claimRewardsPermit@1.0.0.json &&
node scripts/sdk/build-decoders.mjs &&
node --test --test-name-pattern="packaged (decoder snapshot|Aave)" packages/core/tests/runtime.test.mjs
```

WASM 시험은 실제 `@dambi/core/decoders`를 사용하며, 큰 정수와 `restake`/helper/수령인 조건을 읽는 시험 전용 정책으로 Native 판정과 비교한다. 조건이 없는 대조군은 allow여야 한다. 빈 배열의 warn과 잘못된 calldata의 fail-closed도 확인한다. Registry 실행 의존성을 추가하지 않았으며, 제품 Day-1 정책은 그대로다.

## 번들 B2 — 대표 풀 정적 구체화

2026-10-12, B1-2 패키지 커밋 `4aed0ec` 이후 변경: [선택 입력](pool-materialization/selection.json)에 Curve NG·Balancer V3·Uniswap V3 대표 template/context 3개를 고정했다. 기존 Registry builder의 순수 구체화 helper를 SDK 도구로 추출하고 snapshot 생성기에 `--selection` 경로를 추가했다. 원본 template 사본과 정적 context만 읽으며 RPC·resolver·index/cache 보충은 없다. 중복 ID·충돌 route·누락 입력을 거절하고, 전체 후보의 실제 Core 설치 검증이 성공해야 별도 산출물을 저장한다. 개별 JCS digest·전체 바이트 digest·선택 파일·route 수를 metadata에 남긴다. **제품 804개는 변경하지 않았다. 사용자 확인 기준 타입 검사와 구체화·생성 시험 6개, API parity 2개가 통과했다(총 8개·0 실패). 대표 3개 범위의 B2 검증을 완료했다.**

원본은 계획서 B0 표의 세 manifest와 각 protocol의 저장된 universe다. Balancer context는 Router에 대표 한 pool의 USDC/WETH map만 넣으므로 전체 resolver corpus와 동일한 digest를 주장하지 않는다. API parity는 동일한 선택 context에 대한 두 구현의 비교다. token 주소·순서는 고정했지만 별도 token metadata나 live 관측값을 합성하지 않는다. Balancer의 `weighted` 근거·`wethIsEth`, Uniswap의 미주입 slippage·가격 한계·token0 metadata, 각 경로의 raw 의미는 B3/제품 편입 전에 검증한다.

아래는 순수 구체화·생성 검증 6개와 API parity 2개다. 생성 시험은 임시 폴더에서 두 번 생성한 바이트/metadata, 실제 WASM 설치, 잘못된 후보의 기존 산출물 보존을 확인한다. B1-2에서 빌드한 Core를 재사용하므로 Rust/WASM 재빌드는 필요 없다.

```sh
npm --prefix registryV2 run typecheck &&
npm --prefix registryV2 run test:decoder-materialization &&
npm --prefix registry-api test -- src/__tests__/sdk-materialization-parity.test.ts
```

산출물을 파일로 확인할 때는 아래 명령을 별도로 사용한다. 출력은 `pool-materialization/generated/pools-preview/`이며 Git에서 제외한다. 회귀 전용 선택 입력으로 제품 snapshot을 덮어쓰거나 Core 검증을 생략할 수 없다. 원본부터의 SDK 격리 검증은 B3에 남는다.

```sh
npm --prefix registryV2 run build:decoder-snapshot -- \
  --selection ../fixtures/sdk/pool-materialization/selection.json
```

## 번들 B3 — 원문 요청과 격리 생성

2026-10-12, B2 커밋 `2bb877e` 이후 변경: 대표 풀의 raw calldata → Core → 시험용 Cedar 정책 → Verdict를 실제 Native/WASM에서 비교하는 시험 4개를 추가했다. Curve 방향·큰 U256, Balancer 토큰/금액 대응·LP 의도, Uniswap signed amount·수령인, 잘못된 calldata/route 및 Unknown을 구분한다. 시험용 정책은 메모리에서 복제·서명하며 Day-1 원본은 변경하지 않는다. **사용자 격리 검증에서 runtime 15개·check 8개 통과, 남은 실패 0개. Balancer 시험 정책 수정 후 해당 1개만 재시험했으며 기존 통과 14개는 반복하지 않았다. 같은 격리 폴더의 `core:pack`(`npm pack --dry-run`) 정상 종료도 실행 로그로 확인했다. 마지막 정적 경계 검사에서 금지 디렉터리·외부 링크가 없고 시험 수정본이 일치함을 확인해 선택 범위의 B3 검증을 완료했다. 제품 804개와 풀 3개의 회귀 전용 구분은 유지한다.**

기존 생성기는 [`scripts/sdk/build-decoder-snapshot.mjs`](../../scripts/sdk/build-decoder-snapshot.mjs) 하나로 옮겼고 Registry 명령은 wrapper로 유지했다. SDK에서는 이미 사용하는 Rust JCS를 Native runner의 `--canonicalize`로 호출하므로 새 라이브러리·서버·Registry 설치가 필요 없다. [UR/Aave 원본 5개](resolved-decoders/selection.json)를 고정해 기존 799개 기준선과 합친 결과가 제품 804개의 정확한 바이트·metadata와 같은지 검증한다. 전체 804개의 원본 재생성을 의미하지 않는다. 풀 3개는 원본 template/context부터 두 번 생성하고 그 산출물을 raw 시험에서 소비한다.

격리 도구는 새 입력과 생성기를 복사하고, Core 빌드 후 재구성한 제품을 다시 패키징해 소비한다. Registry·확장·서버 디렉터리 없이 생성부터 검증하며 기존 통합 시험도 이 새 경로에서 실행한다. 다음 명령은 Registry wrapper 타입·원본 사본 일치와 전체 격리 경로를 확인한다. 격리 도구가 필요한 Native/WASM을 자체 빌드하므로 로컬 재빌드를 먼저 할 필요는 없다.

```sh
npm --prefix registryV2 run typecheck &&
npm --prefix registry-api test -- src/__tests__/sdk-materialization-parity.test.ts &&
npm run sdk:verify:isolated
```

로컬에서 풀 시험만 디버깅할 때는 아래를 사용한다. 기존 Core WASM은 재사용하며 변경된 Native runner만 빌드한다. 위 격리 검증까지 통과했다면 이 명령을 반복할 필요는 없다.

```sh
cargo build --locked -p dambi-core --example session_runner &&
npm run bundle:verify:generation &&
node --test --test-name-pattern='selected' packages/core/tests/runtime.test.mjs
```

Balancer의 `weighted` 상수·`wethIsEth` 누락, Uniswap 가격 한계 미반영·token0 metadata 부재는 제품 편입 전 남은 사항이다. Uniswap exact-input의 Cedar `slippageBp=10000`은 최소 출력 0에서 도출한 값이며 실제 시세 관측이 아니다. 위 시험의 allow/deny는 입력 보존과 정책 연결의 증거로, 거래 실행 가능성이나 가격 검증의 증거가 아니다.

## 번들 B4 — 어댑터 인계

2026-10-12, B3 `cb3d52b` 기준: [제품·요청 범위](../../contracts/core-v1/snapshot-selection.proposal.json)와 [첫 Fact 계약](first-fact-contract.json)을 현재 코드에 맞춰 갱신하고 A1/A2 운영 설정의 담당·확인 시점을 연결했다. JSON 구문·참조 경로·기존 snapshot metadata 정합성을 확인했다. 런타임 변경이 없어 빌드·기능 시험은 반복하지 않았다. 남은 작업은 어댑터 세부 계획·HTTP/RPC 구현 및 실제 통합 검증이다.

## 어댑터 A1-1 — 정책 HTTP 기본

2026-10-12, `feat/adapters`의 A1-1 변경: `@dambi/core/adapters` 진입점, 정책 wrapper 원문 보존, URL·형식·byte 상한·오류·취소 처리와 격리/릴리스 시험 연결을 구현했다. 로컬 HTTP 시험 **8 passed / 0 failed**, TypeScript 빌드·소비자 타입 검사·릴리스 workflow actionlint·diff 검사를 통과했다. package dry-run으로 어댑터 코드/타입 포함과 시험 파일 제외를 확인했다. 전체 격리 빌드와 원격 CI는 이번 변경에서 실행하지 않았다. 다음은 A1-2의 ETag·실제 Core init/refresh 연결이며 실제 배포 API 확인은 A1-3에 남는다.

## 어댑터 A1-2 — ETag·Core 연결

2026-10-12, A1-2 변경 범위(ETag 재사용·동시 요청/취소·Core init/refresh 연결)에 대해 사용자 실행 `core:test:adapters` **16 passed / 0 failed / 0 skipped**. 알려진 실패는 없으며 실제 배포 API 확인(A1-3)은 남아 있다.

## 어댑터 A1-3 — 실제 API 연결

2026-10-12, 만료 문제 조치 후 `core:verify:policy-api` 재실행 **passed**: policy sequence 8, Core init/refresh 성공(HTTP 200→304), 두 단계 모두 unlimited approve `warn`·Fact 0개. 발행 10월 12일 14:53:34 KST, 유효기한 10월 15일 14:53:34 KST. 재발행 Job과 나이 확인 Job의 최근 실행 성공 및 스케줄 활성화(매일 03:00 / 매시간 17분, Asia/Seoul)를 조회했다. 일일 Scheduler의 첫 실행 이력은 아직 없고, Node에서 ETag CORS 노출은 관찰되지 않아 브라우저 소비는 A3에 남는다.

## 어댑터 A2-1 — Fact 입력·EVM codec

2026-10-12, A2-1 변경 범위(입력 검증·ERC-20 ABI·BigInt/U256·JSON-RPC codec)에 대해 사용자 실행 **8 passed / 0 failed / 0 skipped**. 알려진 실패는 없으며 HTTP 조회·FactBatch 조립은 A2-2에 남는다.

## 어댑터 A2-2 — RPC 조회·FactBatch

2026-10-12, A2-2 변경 범위(체인·블록 조회, FactBatch·provenance, 제한 동시성, 부분 실패·취소)에 대해 사용자 실행 **11 passed / 0 failed / 0 skipped**. 알려진 실패는 없으며 실제 Core·RPC 통합은 A2-3에 남는다.

## 어댑터 A2-3 — Core·실제 RPC 연결

2026-10-12, A2-3 변경 범위(Core/HTTP 통합·optional/required·cache/취소·수동 RPC 검증)에 대해 사용자 실행 **7 passed / 0 failed / 0 skipped**. PublicNode mainnet USDC 실연결도 사용자 확인 기준 **passed / complete**, 같은 블록 잔고 대조와 Core 평가(`allow`)를 통과했다. 알려진 실패는 없으며 tarball Node/브라우저 소비는 A3에 남는다.

## 어댑터 A3 — 패키지 소비

2026-10-12, A3 사용자 실행: CI 선택 시험 **10 passed / 0 failed**, tarball 타입·Node **5개 그룹 통과**. Playwright의 OPTIONS 자동 응답을 유발한 요청 가로채기를 제거한 뒤 Chromium 전용 재검증 **5개 그룹 통과**로 소비 검증 총 **10개 그룹·남은 실패 0개**를 확인했다. `497b364`의 [원격 전체 CI](https://github.com/errkat4up/DAMBI/actions/runs/38225781316)도 `core`·`core-consumers`를 포함한 **9개 job 성공 / 0개 실패**를 확인했다. 배포 origin의 실제 API/RPC 브라우저 접근 확인은 별도다.

## 공유 정책 입력

Day-1 정책의 공유 원본은 [`policy-bundles/day1-safety/`](../../policy-bundles/day1-safety/package.json)이다. Cedar 본문과 manifest 10개는 그대로 이동했고 package의 원본 경로만 변경했다. [`policy-bundle.cjs`](../../scripts/sdk/policy-bundle.cjs)가 package 선언 순서대로 `{id, policy, manifest}`를 읽고 직렬화한다. SDK baseline과 기존 확장 asset copier가 같은 함수를 사용하며, DEC-02는 공유 Cedar/manifest를 직접 읽는다. 원본이 없으면 빈 set 또는 합성 manifest로 대체하지 않는다.

## 정책·Fact 범위

| 정책 | 적용 조건 | 실제 severity / 기대 판정 | 외부 Fact |
| --- | --- | --- | --- |
| `unlimited-approval-deny` | ERC-20 approve, 정확한 uint160/uint256 최대값, Permit2 spender 제외 | warn / warn | 없음 |
| `send-first-time-or-burn-recipient-warn` | ERC-20 transfer의 zero·dead 수령 주소 | deny / fail | 없음 |
| `unknown-blind-sign-warning` | Unknown Action | warn / warn | 없음 |
| `permit2-sign-allowance-confirm` | Permit2 allowance 서명, 금액 0 포함 | warn / warn | 없음 |
| `swap-recipient-not-self-deny` | swap 수령 주소가 평가 지갑과 다름 | deny / fail | 없음 |

조건이 성립하지 않는 유효 Action은 pass다. 이름의 deny/warn과 실제 severity가 다른 기존 정책도 그대로 유지한다. 첫 수령인 이력 조회는 Day-1 전송 정책에 없으며, 신규 정책으로 추가하지 않았다.

[`day1-policy.cases.json`](day1-policy.cases.json)은 trigger·필요 Action 입력·독립 기대값을 담는다. [`day1-policy.test.mjs`](day1-policy.test.mjs)는 기존 baseline 4개를 그대로 재사용하고, 경계·대소문자 정규화·비적용·필수 입력 누락을 실제 기존 WASM plan/evaluate로 확인한다. 입력 오류는 정책 deny와 구분한다. 기존 API에서 plan은 오류 envelope, evaluate는 `__engine::invalid_input_json` fail을 반환한다.

Fact 0개는 `policy_rpc` 결과가 필요 없다는 뜻이다. 현재 Swap Action의 `live_inputs`와 Permit2 `nonce` 같은 필수 DTO 구조까지 생략할 수 있다는 뜻은 아니다. 위 D3 시험의 해당 값은 합성 입력이며 실제 시장 데이터·nonce 조회의 증거가 아니다. D3 자체는 Action부터의 검사이며, 이후 Core 실행과 UR raw swap 사례 등 현재 검증 범위는 위 B1~B3 기록 및 [B4 인계](../../contracts/core-v1/snapshot-selection.proposal.json)를 따른다.

[`first-fact-contract.json`](first-fact-contract.json)은 후속 A2의 `portfolio.balance` ERC-20 경로를 선정한 인계 자료다. B4에서 현재 공개 `PlannedCall`·`FactBatch`·provenance 계약에 맞췄다. Core의 원본 Fact 검증·projection·cache는 C5/C6에서, 직접 RPC adapter와 실제 조회 검증은 A2에서 완료했다. Day-1에는 활성화하지 않고 기존 catalog의 optional 선언도 유지한다.

## D3 사용자 실행

이번 변경은 Rust/WASM 소스를 바꾸지 않는다. 아래 두 검사는 사용자 실행으로 통과했으며 명령은 재현용으로 보존한다. 첫 명령은 정책 29개, 두 번째는 경로를 바꾼 DEC-02 7개를 실행한다. 기록 갱신을 위한 재시험·재빌드는 필요 없다.

```sh
cd /Users/spu/SDKdambi/DAMBI
npm run policy:test && npm run decoder:test:approve-policy
```

정책 29개는 이관 경계 3개 + Day-1 메타 계약 1개 + 기존 baseline 4개 + 추가 판정 11개 + 입력 누락 10개다. decoder 전체 재시험은 관련 decoder 소스 변경이나 실패가 생길 때만 확대한다. CI는 기존 WASM 빌드 결과를 재사용해 `policy:test`를 실행한다.

필요한 JS/WASM 쌍이 없거나 Rust 소스가 달라진 경우에만 직접 생성한다. Registry 의존성이 없는 경우에만 `npm ci --prefix registryV2`를 별도로 실행한다.

```sh
wasm-pack build crates/policy-engine-wasm --target web --release --out-dir pkg --out-name policy_engine_wasm
```

## C2c Native Core 회귀

`core:test:fixtures`는 DEC 인계 목록의 10개 시험 파일과 D3 두 파일을 Native `dambi-core`에 연결한다. 기존 case ID·기대값·Registry 생성·설치 조합·digest 검사는 그대로 사용한다. 기존 DEC 589개와 D3 29개를 합친 실행이며 새 지원 사례를 추가한 것이 아니다. WASM·확장·서버가 필요 없고, 바이너리나 필수 자료가 없으면 실패한다.

Rust의 정책 평가 30개·HL 26개·JavaScript가 보존하지 못하는 숫자 원문 2개도 Core로 옮겼다. HL 정책과 숫자 원문 입력은 `crates/dambi-core/tests/fixtures/` 안에 고정되어 있으며 앱 seed를 읽지 않는다. baseline은 기존 공유 원본을 그대로 사용한다. EST는 editor bridge 시험으로 기존 crate에 유지하되 생성물을 임시 디렉터리에 쓰고 삭제한다. diagnosis용 기존 fixture helper도 해당 crate 내부에만 남긴다.

사용자가 저장소 root에서 다음을 실행한다. 이관한 시험의 새 실행 경계를 확인하는 것이므로 전체 workspace 재시험이나 WASM 재빌드는 필요 없다.

```sh
cargo test --locked -p dambi-core
cargo test --locked -p policy-engine-wasm --lib diagnosis_exports::tests
cargo test --locked -p policy-engine-wasm --test est_roundtrip
cargo build --locked -p dambi-core --example fixture_runner
npm run core:test:fixtures
```

Registry 의존성은 기존 Decoder 시험과 같다. 없을 때만 `npm ci --prefix registryV2`를 실행한다. 기본 바이너리는 `target/debug/examples/fixture_runner`이며 다른 출력 위치를 쓰면 `DAMBI_CORE_FIXTURE_BIN`으로 지정한다. SDK 명령은 `DAMBI_FIXTURE_BACKEND=native`를 고정하며 자동 빌드·WASM fallback을 하지 않는다. 기존 `decoder:test`와 `policy:test`는 기본적으로 legacy WASM 비교 경로를 유지한다. CI의 Native fixture 검사는 Rust job에서 독립적으로 실행한다.

## 결과 기록

2026-09-13, 기준 커밋 `40a268c` 이후 D3 변경(공유 원본 이동·소비자 전환·정책/Fact fixture·CI 진입점)은 **사용자 제공 실행 로그 기준 검증 완료**다. `policy:test`는 **29/29 통과**(`duration_ms=445.847167`), `decoder:test:approve-policy`는 **7/7 통과**(`duration_ms=1546.184`)했으며 두 실행 모두 suites·실패·취소·건너뛰기·todo는 0이다. 중간의 `zsh: command not found: decoder:test:approve-policy`는 npm script 이름을 직접 실행한 명령 오류이며, 이후 `npm run decoder:test:approve-policy`로 정상 실행해 통과했다. 기존 정적 대조에서 Cedar/manifest 10개와 직렬화 baseline hash 불변 및 변경 JavaScript 구문을 확인했다. D3 변경은 미커밋 상태이며, 이번 기록 갱신에서는 빌드·시험·설치·커밋·푸시를 실행하지 않았다.

다음 단계는 D4 계약 초안 및 제품 snapshot 범위 결정이다. D4 상세 단계는 [기존 개발 계획](../../docs/sdk-migration/decoder-core-adapters-plan.md#d4-core에-넘길-번들고정-스냅샷)을 따른다. 첫 Fact method의 runtime 검증은 후속 Core·A2 단계에 남는다. 모든 번들 구현·정상/오류 API fixture·실제 서명 검증·Core 연결은 이번 D3 완료 범위에 포함하지 않는다.

## kkori 인증서 v1

2026-11-29, `main@a6e1e80` 기반 초기 로컬 커밋 `ac3cc24`의 변경 범위: EAS 계약·codec/verifier, SDK Native/WASM·전송/지원 Swap 연결, V2 이력·거래량·고정 슬롯 분석, PostgreSQL cursor/evidence/job/API, 발급·nonce 예약·복구 도구, 지갑 예제와 CI 연결. [단계 상태](../../docs/sdk-migration/kkori-development-plan.md#9-구현-순서와-완료-조건)와 [사용 방법·제한](../../packages/core/docs/kkori.md)을 함께 본다.

| 검증 | 결과 |
| --- | --- |
| SDK runtime·adapter·지갑 예제 | 262 통과 / 0 실패 |
| Native kkori·기존 session | 29 통과 / 0 실패 |
| 분석 / 서버 기본 / 실제 PostgreSQL / 실제 CLI·DB 발급 연결 | 각각 12 / 5 / 1 / 1 통과, 0 실패 |
| RPC·발급·DB bridge·Rust→JS 계약 / 실제 EAS Anvil 수명주기 | 각각 20 / 1 통과, 0 실패 |
| 별도 scam fixture / CI 선택·워크플로·시험목록·격리 도구 | 각각 18 / 25 통과, 0 실패 |
| 동일 npm tarball의 Node·Chromium·소비자 타입 | 14개 그룹 통과 |

Core/WASM 빌드·TypeScript·관련 Rust Clippy·diff 검사를 통과했다. 초기 runtime 시험의 생성 fixture 누락은 fixture/session runner 준비 후 관련 시험 재실행으로 해소했다. 비공개 Nodit 설정의 실제 HTTPS로 chain·EAS proxy/implementation·pool identity·Swap 조회를 확인했고, collector는 finalized `42591631–42591633` 3블록 저장→커서 재개(추가 0블록), 과거 reserve seed 조회를 확인했다. 이 좁은 구간의 Sync/Swap은 0개이므로 거래량 탐지의 실측 성능 증거로 사용하지 않는다. DB·Anvil 검증용 로컬 리소스는 정리했다. 실제 EAS 시험은 upstream 1.4.0 계약이며 GIWA beta 배포의 발급 수용시험을 대신하지 않는다.

초기 커밋 시점의 남은 문제: 실제 GIWA schema 등록·UID 발급/갱신/철회, 호스트 서명기와 운영 스케줄 연결, 제품 preset·freshness/만료 주기 보정, 장기 이력·지연 검증 및 공식 Dojang 연동. 전체 원격 CI와 운영 배포는 실행하지 않았다. 사용자가 지정한 공개 발행자와 unsigned 등록 요청은 `contracts/kkori-v1/`에 준비했으며, 비공개 설정값은 변경 파일에 포함되지 않는다. 초기 커밋에서는 푸시·GIWA 거래 전송을 하지 않았다.

후속 변경(`ac3cc24` 이후): 발급/철회 영수증과 EAS 상태 대조, finalized 전이, 공통 nonce 예약, v2 DB 업그레이드, quarantine 중 누락 hash·UID 복구, bounded watcher를 구현했다. 관련 JS **28/28**, 서버 기본 **6/6**, 실제 PostgreSQL **2/2**, 실제 EAS 기본 통합 **2/2** 및 EAS+Rust CLI+PostgreSQL 시나리오 **1/1**, CI·시험목록 도구 **9/9**를 통과했다(최종 실패·skip 0). Rust Clippy·형식·diff 검사도 통과했다. 실제 reorg/raw 거래 재실행, 전송 결과 불명→격리→hash 복구, 철회 직후 격리→최종 철회, 발급/철회 영수증 분리와 기존 DB migration 재실행을 확인했다. 임시 DB·Anvil·접속 파일은 정리했고, 변경 없는 SDK/WASM 전체 검증은 반복하지 않았다. 이 후속 커밋 시점에는 호스트의 실제 서명 연결·스케줄 설정과 GIWA 온체인 수용시험이 남았다.


2026-11-29 K7 후속(`1a593fd` 이후): 한 요청만 처리하는 브라우저 지갑 브리지·한국어 검토 화면, nonce 영속 기록/재검사, 반환 거래 RPC 대조와 CI 연결을 구현했다. 브리지 **6/6**, 발급 도구 **9/9**, RPC **4/4**, CI·시험목록 **9/9** 통과(총 **28 통과 / 0 실패**). 실제 Chrome/Rabby에서 사용자가 두 거래를 직접 승인했다.

- 스키마 등록: [거래](https://sepolia-explorer.giwa.io/tx/0xcdfe515f4dfa00d1cc740c440b07a5914b123273a13d6ffa3a1cf064520bac9f), 블록 `42595925`.
- 첫 인증서 발급: [거래](https://sepolia-explorer.giwa.io/tx/0x9dbebf8d0166a3e2d4121d2e2ee15890d4767782f37d3d68543144bebaa25ce8), 블록 `42596199`, UID `0x7745df5cb728e09ff906829b24043b196b10b77bb25d8768507b525fd1981536`.
- 17:56 KST, Nodit의 finalized `42596394`에서 등록 스키마 일치와 발급 DB 상태 `finalized`를 확인했다. SDK는 확정 전 `latest_unconfirmed`, 확정 후 **`verified`**를 반환했고 예상 UID·전체 payload가 일치했다. 공개 GIWA RPC도 같은 확정 블록·발급 블록 hash를 반환했다.
- 실제 241블록·Sync/Swap 각 1건의 데모 정책(`kkori-giwa-sepolia-demo-v1`) 결과는 **WARN 2 / PASS 0 / UNKNOWN 0**, 만료 **2026-11-29 18:59 KST**다. 실거래 다음 0거래량 버킷의 하락이 겹친 두 lookback 슬롯에서 경고로 집계됐다. 운영 preset 보정 결과로 해석하지 않는다.

사용자 승인한 임시 HTTPS로 evidence/raw를 제공하며 발급 전 원본 길이·SHA-256과 manifest 해시를 검증했다. SDK 검증은 온체인 상태와 manifest 범위이며 원본 분석 전체 재계산은 포함하지 않는다. 원본·서명 journal·SDK 결과·최종 DB 백업은 `~/.config/dambi/kkori-k7/`에 보존했다. 배포 pin은 공식 GIWA genesis 및 Explorer runtime과 대조했으나 implementation은 Explorer의 partial verification 상태여서 독립 재현 빌드 검증으로 주장하지 않는다. 남은 범위는 실제 갱신·철회 수용, 운영 preset·스케줄·정식 근거 호스팅 및 Dojang 연동이다. 비공개 접속값은 커밋에 포함하지 않았고 원격 푸시는 하지 않았다.


PR 통합 검증(2026-11-29, `be83ed1` + `main@2c6b0eb`): 소스 복사 목록과 소비자 시험 충돌을 양쪽 기능 보존으로 해결하고, Anvil/Hub가 같은 검증 tarball의 dist를 사용하도록 CI 순서를 보정했다. 통합 소스로 Native/WASM 재빌드·타입 검사를 통과했고, Native session **31/31**, SDK runtime·adapter **277/277**, Node/Chromium 동일 tarball **20개 그룹**, CI 선택·격리·목록·정책 **26/26**, worker wire **1/1**을 통과했다(실패·skip 0). 원격 PR CI와 병합은 이후 GitHub 상태에서 확인한다.
