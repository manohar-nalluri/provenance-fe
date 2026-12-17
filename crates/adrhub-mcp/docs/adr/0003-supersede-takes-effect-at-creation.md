# Supersede takes effect when the new record is created

When the Agent creates a Decision Record that Supersedes others, the old records become Superseded immediately, even though the new one is still Pending. The old records drop out of Default Results at once, so the Agent stops building on a decision it has just replaced. The new record lists what it `supersedes`; each old record points to it with `superseded_by`. If the new record is later Rejected, it is not rolled back: another record is created that Supersedes the rejected one.

## Considered Options

- **Supersede only when the new record is Accepted**: rejected; the Agent would keep seeing the decision it just replaced until the merge.
