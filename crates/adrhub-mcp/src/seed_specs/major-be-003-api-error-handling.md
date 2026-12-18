# Spec: API error handling

Status: in progress

## Problem Statement

Each of the eight services answered errors in its own way. Some controllers returned a dict with `error`, some raised FastAPI's `HTTPException` with a bare `detail` string, some let exceptions escape as a 500 with an HTML body, and Yardi or Snowflake failures surfaced as generic server errors with the upstream message lost. The mobile app and the admin web had to special-case each endpoint to show a sensible message, and when a property manager reported an error there was nothing in the response to tie it to the server logs. Validation errors from Pydantic came back in FastAPI's default nested shape, which the clients could not display.

## Solution

Every service answers every error in one JSON shape built by `error_response` in `shared/utils/response_factory.py`: a status, an error type code, a human-readable message, the service name and route, a timestamp, and the request ID from the `X-Request-ID` context. Controllers and services raise typed exceptions from `shared/models/exception.py` (`BadRequestException`, `NotFoundException`, `ConflictException`, `YardiTimeoutException` and so on) instead of building responses. One set of handlers in `shared/utils/exception_handler.py`, registered on every app, maps each exception type to a status code and type, reports it to Vigil, and returns the standard body.

## User Stories

### Consistent responses

1. As a property manager, I want every error to show a readable message, so that I know whether to retry or call support.
2. As a developer of the mobile app, I want every error in the same JSON shape with a `type` and `message`, so that one error handler covers every endpoint.
3. As an on-call engineer, I want every error body to include the request ID, so that I can find the matching log lines immediately.
4. As a developer, I want validation errors flattened into a readable message naming the bad field, so that clients can show it next to the input.
5. As a developer, I want response keys in camelCase like success responses, so that clients do not mix conventions.

### Raising errors

6. As a developer, I want to raise `NotFoundException("Work order not found")` from a service, so that I never build a response by hand.
7. As a developer, I want distinct exceptions for Yardi connection, response and timeout failures, so that clients can tell "Yardi is down" from "bad input".
8. As a developer, I want `ParameterMismatchException` to name the missing parameter and the Snowflake query, so that query errors are self-explanatory.
9. As a developer, I want error type constants such as `YARDI_CONNECTION_ERROR` and `DB_CONNECTION_ERROR` in `shared/constant/error_type.py`, so that types are spelled the same everywhere.
10. As an on-call engineer, I want any unexpected exception caught by a generic handler and returned as a 500 in the standard shape, so that no stack trace or HTML ever reaches a client.

### Related work

11. As an on-call engineer, I want a health check endpoint on every service, so that PM2 restarts and deploy checks can tell a live service from a hung one.
12. As a property manager, I want the public API rate limited per client, so that one misbehaving integration cannot slow the app for everyone.
13. As a developer, I want a rate-limited request to get a 429 in the standard error shape, so that clients handle it like any other error.

## Implementation Decisions

- **Typed exceptions.** All custom exceptions extend `BaseCustomException` in `shared/models/exception.py` and carry a default message; `HmmHttpException` wraps FastAPI's `HTTPException` for cases that need an explicit status.
- **One handler per type.** `exception_handler.py` defines `bad_request_handler` (400), `not_found_handler` (404), `unauthorized_handler` (401), `conflict_handler` (409), `internal_server_exception_handler` and `generic_exception_handler` (500), plus Yardi and Snowflake handlers and `validation_exception_handler` for `RequestValidationError`.
- **One builder.** Every handler returns `error_response(request, message, error_stack, status_code, type)`, which fills `ErrorResponse` from `shared/models/response.py` with `service_name`, `service_version` and `api_version` from `request.state` and camel-cases the keys.
- **Request ID in the body.** `error_response` adds the current request ID from `shared/utils/request_id.py`, the same value returned in the `X-Request-ID` header.
- **Vigil on every handled error.** Each handler calls `ErrorManager.capture_exception` with `get_vigil_exception_extra_attributes`.
- **Health checks.** Each service exposes a `health_check` router (for example `services/notification_service/app/controller/health_check.py`, mounted under `/api/v1/hmm` in core_service).

## Testing Decisions

- For each exception type, raise it from a test route and assert status code, `type`, `message` and `requestId` in the body.
- Send an invalid payload and assert the flattened validation message names the field.
- Assert an unexpected `RuntimeError` returns a 500 in the standard shape with no stack trace in `message`.

## Out of Scope

- Localised error messages.
- Retry hints such as `Retry-After`, except on rate-limited responses.
- Changing the success response shape.

## Further Notes

- `ErrorResponse` does not yet carry the request ID; adding it is the remaining work on this spec.
- Rate limiting is tracked as follow-up work and has not been implemented yet.
