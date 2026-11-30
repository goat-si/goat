# Screen tool redaction parity

GOAT logs written between goat2 79c1f086 and this fix could in principle contain ACP cell source when a screen dispatcher call included a foreign embedded tool name. None are expected: ACP engines return `screen_engine_not_ready` and the feature was not used. By owner decision, no migration is planned.
