# The server mints IDs from a hashed email

ADR IDs and Spec IDs are `<Author Hash>_ADR|Spec_<Number>_<Functional Name>`. The server builds everything except the Functional Name: the Author Hash is the first 8 hex characters of SHA-256 of the lowercased, trimmed `git config user.email`, and the Number is a per-author counter within the Project. The Agent never chooses the prefix or number, so IDs stay unique across developers working offline, and the email never appears in code comments that cite the ID.

## Considered Options

- **Git username**: rejected; not unique, and it puts a real name in the codebase.
- **One counter per Project**: rejected; two offline developers would mint the same number.

## Consequences

The hash can be reversed by guessing likely emails, so it hides emails from casual readers only. 8 hex characters can collide (about 0.01% at 1,000 developers); a collision only makes two authors share a counter, and IDs stay unique.
