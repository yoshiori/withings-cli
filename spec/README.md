# Withings OpenAPI document

`openapi.yaml` is the official OpenAPI 3.0 document of the Withings API,
downloaded unchanged on 2026-12-06 with:

```sh
curl -sS -A "withings-dev/0.1" https://developer.withings.com/openapi.yaml -o spec/openapi.yaml
```

It is the source of truth for services, parameters, response fields and
status codes. Never edit it by hand; to update it, download it again and
note the new date here.

The document is Withings' own material; it is kept here as a reference for
development and is excluded from the published crates.
