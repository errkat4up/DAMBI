# 꼬리 인증서 계약 v1

`schema.json`은 등록할 EAS 스키마 문자열·resolver·철회 가능 여부와 enum을 고정한다. `abi.json`은 이 기능이 사용하는 EAS/SchemaRegistry ABI다. `vector.json`은 TypeScript/Rust/발급 도구가 공유하는 정상 벡터다. payload/envelope ABI는 Foundry `cast abi-encode`, schema UID는 `cast keccak`, 네 가지 자료 해시는 Python `hashlib.sha256`으로 독립 대조했다.

스키마 UID `0xb978c9949e1bf5931073a581b822aefd8dff50a0ec60190b7df1049afc9068af`는 zero resolver 및 `revocable=true`에 대한 고정 계산값이다. 네트워크 등록은 해당 체인의 등록 거래와 스키마 상태를 별도로 확인한다. 실제 발급은 EAS `recipient=token`, 개별 `revocable=true`, 유한 `expirationTime`을 사용한다. `refUID`만으로 이전 증명이 철회되지 않는다.

## 자료와 해시

자료 해시는 `0x` + 소문자 SHA-256 hex다. 입력은 UTF-8로 인코딩한 `canonicalJson({domain,value})`다.

| 자료 | domain | value |
| --- | --- | --- |
| 시장 범위 | `dambi.kkori.scope.v1` | `{chainId,token,pool,factory,quoteToken,venue,dataVersion:1}` |
| 정책 | `dambi.kkori.policy.v1` | 공개된 정책 원문 객체 |
| 설정 | `dambi.kkori.config.v1` | 공개된 기본 파라미터 원문 객체 |
| 근거 | `dambi.kkori.evidence.v1` | 아래 manifest 객체 |

JCS의 정수 부분집합을 사용한다. 객체 키는 UTF-16 코드 단위 순서로 정렬하고 배열 순서는 보존한다. 수치는 JS safe integer만 허용하며 소수·큰 uint는 정규화된 10진 문자열로 표현한다. 음수 0, NaN, Infinity, undefined, 짝이 없는 UTF-16 surrogate는 금지한다. 주소와 digest는 소문자다. `chainId`는 `eip155:91342`, EAS payload의 `subjectChainId`는 `"91342"`다. 스키마 UID와 EAS selector에는 SHA-256이 아닌 Keccak-256을 사용한다.

HTTP evidence 응답은 wrapper가 아닌 **canonicalJson(manifest) 바이트**다. 빈칸·BOM·중복 키·trailing newline을 넣지 않는다. manifest는 다음 필드를 가진다.

```ts
{
  formatVersion: 1,
  scope, policy, config,
  summary, // KkoriCertificate에서 evidenceHash/evidenceURI만 제외
  slots: [{ atSec, status: "pass" | "warn" | "deny" | "unknown", ...reasons }],
  artifacts: [{ hash, uri, bytes }]
}
```

슬롯은 정확히 N개, `atSec=windowStart+(i+1)*evaluationStepSec` 순서다. 상태별 건수는 온체인 요약과 일치해야 한다. `artifacts[].hash`는 원본 파일 바이트 자체의 SHA-256이며 domain wrapper를 쓰지 않는다. `bytes`는 양의 정수 바이트 길이다. 발급자는 원본도 실제로 제공해야 한다. SDK 기본 검증은 manifest와 참조 형식까지 확인하며 **원본 artifact 전체 다운로드·재계산은 하지 않는다**. 상세 원본 검증을 완료한 것으로 표시하지 않는다.

EAS의 windowStart/windowEnd/currentRiskAt 및 envelope 시간은 Unix seconds다. SDK anchor.timestampMs, verifiedAt 및 시간 한도는 Unix milliseconds다. `sequence`, `observedBlockNumber`, `subjectChainId`는 JSON에서 10진 문자열이다. 기본 v1은 경고 규칙만 사용하므로 `denyCount=0`, `currentRisk=deny`는 예약값으로 거절한다.

## 검증과 캐시

SDK는 명시적으로 주입된 RPC를 신뢰 경계로 삼는다. API의 `verified` 필드나 candidate UID를 신뢰하지 않는다. 고정된 chain/EAS/registry runtime bytes/version, EIP-1967 구현 주소·코드, 등록된 스키마, issuer, recipient, 대상/정책/설정, 유한 만료·철회, 관측 블록, manifest를 확인한다. Beacon proxy는 미지원으로 거절한다. deployment pin은 신뢰된 배포 자료에서 확보해야 하며 같은 RPC로 읽은 값을 자동 신뢰 설정으로 설치하지 않는다.

최초 검색은 registrationBlock부터 latest까지, 이후에는 저장된 cursor의 canonical hash를 재확인하고 새 블록의 Attested 로그만 검색한다. 최신 sequence의 UID 하나를 유지하며 매 요청 getAttestation으로 상태를 다시 확인한다. 최신 증명이 만료·철회·기준 불일치이면 이전 정상 증명으로 돌아가지 않는다. 확정되지 않은 더 높은 sequence는 `latest_unconfirmed`다. 저장된 cursor가 재구성되면 해당 요청은 reorg로 실패하고 다음 요청에서 등록 지점부터 제한된 범위를 재검색한다.

모든 상태 조회는 고정 블록 hash와 `requireCanonical:true`를 사용하며 완료 직전에 canonical hash를 다시 확인한다. 검색 범위·로그·후보·응답·근거·시간 한도를 넘으면 unavailable로 반환한다. 지원하지 않는 블록 태그나 EIP-1898 요청을 latest/번호 조회로 조용히 대체하지 않는다. 조회 RPC의 완전성은 신뢰 전제이며 이 검증기는 light client가 아니다.

prefetch는 불변 evidence만 재사용한다. 상태/최신성은 서명 직전 재조회한다. 같은 기준 블록을 다시 읽어도 첫 검증 시각의 lease를 연장하지 않는다. 인스턴스의 trust는 생성 시 복사되며 변경하려면 새 client를 만든다. cursor·sequence·lease는 설정된 scope 수만큼 제한되고, evidence는 별도 LRU 한도로 제한된다. 재시작 후 처음부터 검색할 수 없는 장기 범위는 운영자가 검증된 인덱서/검색 설계로 확장해야 하며 현재 구현은 resource_limit로 명시 실패한다.
