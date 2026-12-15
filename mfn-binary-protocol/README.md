# MFN native framing

Use the [v2 module](src/v2/mod.rs) for synchronous frames or enable the default `async`
feature for Tokio I/O. A frame starts with a four-byte little-endian unsigned body length,
followed by that many UTF-8 JSON bytes (1 byte to 10 MiB). See the [encoded ping](../docs/contracts/v2-golden.json).
An example health request body is:

```json
{"version":2,"request_id":"probe-1","operation":"health.get","payload":{}}
```

Validate the response against the originating request ID. Treat errors, timeouts and
malformed frames as failures, not evidence of readiness. Use [bounded decoding](src/v2/frame.rs)
and check the [operation contract](../mfn-core/README.md) before dispatch.

[Build and test](../README.md) · [License](../LICENSE)
