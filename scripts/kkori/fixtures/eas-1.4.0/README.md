# 실제 EAS 로컬 통합 시험 fixture

`artifacts.json`은 upstream [`eas-contracts` npm 1.9.0 소스](https://github.com/ethereum-attestation-service/eas-contracts/tree/3683c3ec9383091eebd6f183e67b485e09a53dd7)의 공식 npm 패키지 `@ethereum-attestation-service/eas-contracts@1.9.0`에서 추출한 **실제 EAS·SchemaRegistry creation bytecode**다. 두 컨트랙트의 `version()`은 `1.4.0`이다. Solidity 함수를 흉내 낸 mock이 아니다. MIT 라이선스 원문을 `LICENSE`에 보존했다.

출처·npm tarball URL·배포 무결성(SHA-512)·원본 artifact SHA-256·creation bytecode SHA-256은 `artifacts.json`에 있다. 재생성 시 `npm pack @ethereum-attestation-service/eas-contracts@1.9.0 --ignore-scripts`로 받은 tarball의 integrity를 먼저 대조하고, 다음 두 JSON의 `bytecode`를 추출한다. upstream 설치 스크립트나 Hardhat 의존성 설치는 필요 없다.

- `package/artifacts/contracts/EAS.sol/EAS.json`
- `package/artifacts/contracts/SchemaRegistry.sol/SchemaRegistry.json`

실행: SDK TypeScript 출력이 준비된 상태에서 `node --test scripts/kkori/eas.integration.test.mjs`. `anvil`이 PATH에 있어야 한다. 네트워크 다운로드는 시험 실행 중 하지 않는다.

시험은 독립 loopback Anvil(chain ID 91342)을 직접 시작하고 종료한다. 실제 constructor를 먼저 실행하고, issuer 도구가 고정한 GIWA predeploy 주소에 생성된 runtime을 `anvil_setCode`로 설치한다. EAS constructor에는 처음부터 그 SchemaRegistry 주소를 전달하여 immutable 연결을 유지한다. 이후 register/attest/revoke, receipt, 이벤트, SDK `getAttestation` 및 만료 검사는 실제 EVM 실행을 사용한다. SDK의 runtime/version pin은 이 로컬 배포의 코드에만 결속한다. RPC나 evidence 응답을 가짜 EAS 결과로 치환하지 않는다.

검증 범위는 일반 온체인 발급·갱신·철회·만료와 읽기 검증이다. EIP-712 위임 서명, 프록시 업그레이드, 실제 GIWA beta runtime, GIWA finality 운영, DEX 이력 분석의 정확성을 이 시험으로 검증했다고 주장하지 않는다. fixture의 토큰·시장 주소는 로컬 분석 요약의 대상 식별자이며 실제 DEX가 배포되었다는 의미가 아니다. 실제 GIWA에 트랜잭션을 보내지 않는다.
