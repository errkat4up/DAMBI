# SDK 구조 정리 실행계획

기준: `main`의 `a10378ea`(S3 통합). 작업 브랜치: `codex/sdk-structure-maintenance`.

목표는 기존 기능과 공개 API를 유지하면서 SDK의 읽기·수정·검증 경로를 단순하게 만드는 것이다. `main`에 직접 커밋하거나 병합하지 않는다. 정책 판단, 스캠 알고리즘, 지원 체인, 요청 예산과 신뢰 기준은 바꾸지 않는다.

| 순서 | 작업 | 완료 기준 | 상태 |
|---|---|---|---|
| 1 | 시험 실행 목록 통합 | 모든 SDK 시험을 실행 전제별로 분류하고, 패키지·격리 검증이 같은 목록을 사용한다. 온체인 통합은 현재 SDK를 기본 대상으로 사용한다. | 완료 |
| 2 | SDK 사용 문서 정리 | 루트에서 외부 지갑 SDK를 찾을 수 있다. 빠른 시작·사용 계약·운영 검증·과거 기록의 위치가 명확하다. | 완료 |
| 3 | 큰 Rust 모듈 분리 | 디코더와 스캠 세션을 책임별 private 모듈로 분리한다. 공개 Rust/TS 계약과 Native/WASM 동작을 보존한다. | 완료 |
| 4 | 어댑터와 시험 지원 코드 정리 | 정책·일반 EVM·스캠·공통 구현을 묶고 기존 package exports를 유지한다. RPC 스케줄링 책임과 시험 전용 초기화를 분리한다. | 완료 |
| 5 | 릴리스 산출물 재사용 | 격리 빌드한 동일 tarball을 소비자 시험과 npm 배포에 사용한다. 최종 소비자 검증은 유지한다. | 완료 |
| 6 | 통합 검증·인계 | Native, SDK 타입·런타임·어댑터, 특수 WASM, 로컬 Anvil, 설치된 tarball 소비자 검증을 확인한다. 변경은 기능 브랜치에 남긴다. | 완료 |

## 우선순위와 변경 위치

- **P1 — 시험 누락 방지:** `packages/core/package.json`과 `scripts/sdk/verify-isolated.mjs`가 다른 시험 목록을 유지했다. `scripts/sdk/test-suites.json`을 공통 목록으로 두고, 신규 파일 누락·중복·skip을 실패로 처리한다. `fixtures/sdk/onchain-policy/fixtures.mjs`는 과거 F1 패키지 경로 대신 현재 빌드를 기본 사용한다.
- **P2 — SDK 진입 문서:** 루트 `README.md`에서 외부 SDK와 확장 내부 클라이언트를 구분한다. 1,100여 줄의 `packages/core/README.md`는 빠른 시작과 결과 의미를 중심으로 줄이고, 세부 사용법은 `packages/core/docs/`에 둔다. 과거 검증 기록은 현 사용 계약과 분리한다.
- **P2 — 책임별 구현:** `crates/dambi-core/src/decode/mod.rs`의 약 4,000줄을 transaction·typed_data·multicall·dispatch·protocols로 나눈다. `session/scam.rs`의 약 2,300줄은 `session/scam/`의 config·bundle·plan·evaluate·verification으로 나눈다. 독립 알고리즘 crate는 변경하지 않는다.
- **P2 — 어댑터 탐색과 시험 코드:** `packages/core/src/adapters/`를 policy·evm·scam·shared로 묶되 `index.ts`의 공개 export는 유지한다. RPC의 소스 공통 pacing/cooldown을 별도 구현으로 옮긴다. `initializeCoreForScamTest`는 `tests/helpers/`로 이동한다.
- **P2 — 릴리스 중복 빌드:** `.github/workflows/core-release.yml`에서 격리 검증으로 만든 tarball을 artifact로 넘겨 소비자 시험과 publish가 그대로 사용한다. 소스 격리·소비자 검증은 유지한다.

정리 후 주요 위치:

```text
packages/core/
├── README.md                 # 지갑 개발자의 시작점
├── docs/                     # API·정책 소스·Fact·스캠·개발 안내
├── src/
│   ├── adapters/
│   │   ├── index.ts          # 기존 공개 진입점
│   │   ├── policy/
│   │   ├── evm/
│   │   ├── scam/
│   │   └── shared/
│   ├── runtime/              # TS 수명주기·포트 조정
│   ├── ports/                # 주입 계약
│   └── types/                # 공개 데이터 계약
└── tests/helpers/            # 시험 전용 초기화
crates/dambi-core/src/
├── decode/                   # 해석·라우팅 책임별 private 모듈
└── session/scam/             # 스캠 세션 책임별 private 모듈
scripts/sdk/test-suites.json   # 공통 시험 목록
```

## 구현 원칙

- npm의 `.`, `./adapters`, `./decoders`, `./internal`, `./package.json` 진입점과 공개 타입·함수 시그니처를 유지한다. 빈 `/internal`도 이번에는 삭제하지 않는다.
- 이동한 구현은 기존 공개 index에서 재수출한다. 폴더마다 새 npm 패키지나 추상 인터페이스를 만들지 않는다.
- Rust는 기존 `DecoderRegistry`, 세션, 알고리즘 경계를 유지하고 내부 구현만 이동한다. 공통 판정과 프로토콜별 변환을 구분한다.
- `onAwaitingUser`는 기존 경고 알림 동작을 유지한다. 테스트 전용 WASM은 제품 WASM과 별도 출력에 빌드한다.
- 일반 시험과 특수 WASM·Anvil·외부 서비스 시험은 실행 전제를 구분한다. 누락·실패를 skip 성공으로 바꾸지 않는다.
- 구조 변경에 필요한 회귀 시험을 실행한다. 문서만 바뀐 단계에서는 재빌드하지 않는다.

## 검증과 변경 묶음

시험 연결, 문서, Rust/TS 구조, 릴리스 연결을 검토 가능한 변경 묶음으로 관리한다. 모듈 이동은 판단 로직 변경과 섞지 않는다. 관련 검증을 통과한 뒤 기능 브랜치에 커밋하고, 최종 변경 범위·통과/실패·남은 문제는 아래 한 곳에 기록한다.

## 최종 결과

- 검증 범위: `a10378ea` 기준 위 1–5단계 변경. 기존 package exports와 어댑터 공개 export 목록 일치.
- Native **101/101**, SDK runtime/adapter **239/239**, 특수 WASM **18/18**, Anvil **2/2**, 시험 runner·CI 구성 **25/25** 통과. 최종 실패·skip 0.
- 새 소스 격리 빌드 통과. 동일 격리 tarball로 설치형 Node·Chromium·타입 소비자 **12/12 그룹** 통과. 기존 확장 WASM crate 컴파일과 Rust format, SDK 타입 검사도 통과.
- 수정 중 확인한 문제: 직접 시험 실행 전 풀 fixture 미생성, 특수 WASM 빌드 옵션 순서, 빈 시험 파일의 Node 성공 집계. 준비 경로·옵션 순서를 바로잡고 빈 파일을 거부하는 회귀 시험으로 해결했다.
- 제한: 로컬 macOS/Node 25에서 검증했다. GitHub Actions 실행과 실제 npm 게시, 외부 GIWA/RPC 운영 시험은 이번 검증에 포함하지 않는다. 정책·지원 범위·알고리즘 로직은 바꾸지 않았다.
- `main`은 변경하지 않으며, 기능 브랜치의 커밋을 검토한 뒤 별도 병합한다.
