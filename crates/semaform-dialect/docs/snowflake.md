# What the SQL for Snowflake rests on

**No Snowflake account has run this SQL.** Everything here rests on Snowflake's documentation.

Each rule has a state, which decides whether SQL is written:

| State | Needs |
|---|---|
| documented | A page that was read, with a short quote for each point that a result depends on |
| run | A run in an account, with its date and the cases that it covers |
| open | Nothing is written. The table says what is missing |

A rule can have several rows. It is open if one of them is. The tests compare this table with
`tests/cases/snowflake.tsv`: a case that rests on an open rule has to be a refusal.

| Rule | State | Page | Quote, or what is missing | Read |
|---|---|---|---|---|
| `names` | documented | <https://docs.snowflake.com/en/sql-reference/identifiers-syntax> | A name in quotes keeps its case and may have any character; `"` is doubled. At most 255 characters | 2026-12-29 |
| `strings` | documented | <https://docs.snowflake.com/en/sql-reference/data-types-text> | Two single quotes stand for one, and `\\` for a backslash. `\n` and `\r` are line breaks | 2026-12-29 |
| `numbers` | documented | <https://docs.snowflake.com/en/sql-reference/data-types-numeric> | "Numbers up to 38 digits, with an optional precision and scale". The type of a number without quotes is not documented, so it is text in a cast | 2026-12-29 |
| `numbers` | documented | <https://docs.snowflake.com/en/sql-reference/functions/cast> | "If the scale is not sufficient to hold the input value, the function rounds the value." Every literal gets the scale that it needs | 2026-12-29 |
| `number-casts` | documented | <https://docs.snowflake.com/en/sql-reference/functions/cast> | "If the precision is not sufficient to hold the input value, the function raises an error." | 2026-12-29 |
| `double-casts` | documented | <https://docs.snowflake.com/en/sql-reference/data-types-numeric> | "Precision is approximately 15 digits." | 2026-12-29 |
| `booleans` | documented | <https://docs.snowflake.com/en/sql-reference/data-types-logical> | "BOOLEAN can also have an UNKNOWN value, which is represented by NULL." | 2026-12-29 |
| `nulls` | documented | <https://docs.snowflake.com/en/sql-reference/functions/in> | "As in most contexts, NULL is not equal to NULL." | 2026-12-29 |
| `signs` | documented | <https://docs.snowflake.com/en/sql-reference/operators-arithmetic> | "Unary arithmetic operations have the same output precision and scale as the input precision and scale" | 2026-12-29 |
| `comparisons` | documented | <https://docs.snowflake.com/en/sql-reference/operators-comparison> | "Comparison operators are used to test the equality of two input expressions." Both sides have the same type | 2026-12-29 |
| `comparisons` | documented | <https://docs.snowflake.com/en/sql-reference/collation> | "by default, strings are compared according to the Unicode codes that represent the characters in the string." | 2026-12-29 |
| `logic` | documented | <https://docs.snowflake.com/en/sql-reference/operators-logical> | The page has tables with null for `AND`, `OR` and `NOT`. Every operand that is an operator has parentheses | 2026-12-29 |
| `is-null` | documented | <https://docs.snowflake.com/en/sql-reference/functions/is-null> | "the value is TRUE if the expression is NULL. Otherwise, returns FALSE." | 2026-12-29 |
| `is-distinct` | documented | <https://docs.snowflake.com/en/sql-reference/functions/is-distinct-from> | "The function is NULL-safe, meaning it treats NULLs as known values for comparing equality." | 2026-12-29 |
| `between` | documented | <https://docs.snowflake.com/en/sql-reference/functions/between> | "expr BETWEEN lower_bound AND upper_bound is equivalent to expr >= lower_bound AND expr <= upper_bound." | 2026-12-29 |
| `in` | documented | <https://docs.snowflake.com/en/sql-reference/functions/in> | If the value is null, the result is null, "whether or not the list or subquery contains NULL." | 2026-12-29 |
| `like` | documented | <https://docs.snowflake.com/en/sql-reference/functions/like> | "There is no default escape character." "returns NULL if any argument is NULL." The pattern covers the whole text | 2026-12-29 |
| `ilike` | documented | <https://docs.snowflake.com/en/sql-reference/functions/ilike> | "There is no default escape character." "returns NULL if any argument is NULL." | 2026-12-29 |
| `case` | documented | <https://docs.snowflake.com/en/sql-reference/functions/case> | "If no ELSE clause is present, and no matches are found, then the result is NULL." "a NULL CASE expression matches none of the WHEN expressions". The type of the result is not documented, so it is cast where it matters | 2026-12-29 |
| `date-literals` | documented | <https://docs.snowflake.com/en/sql-reference/date-time-input-output> | "Snowflake strongly recommends specifying the format explicitly". Only literals that were checked are written | 2026-12-29 |
| `date-casts` | documented | <https://docs.snowflake.com/en/sql-reference/data-type-conversion> | "converting a DATE value to a TIMESTAMP_NTZ value causes the hour, minute, second, and fractional seconds to be set to 0." | 2026-12-29 |
| `offset-comparisons` | documented | <https://docs.snowflake.com/en/sql-reference/data-types-datetime> | "TIMESTAMP_TZ values are compared based on their times in UTC." | 2026-12-29 |
| `mixed-types` | open | - | Whether and how operands of different kinds are converted depends on where they stand | - |
| `local-timestamps` | open | - | How two `TIMESTAMP_LTZ` are compared. They are "performed in the current session's time zone" | - |
| `offset-timestamps` | open | - | What `CASE` and functions do with values of different offsets | - |
| `current-time` | open | - | Whose day it is. The portable language does not say, and the session's time zone decides in Snowflake | - |
| `measures` | open | - | A Semantic View has no name for a measure of its source | - |
| `add` | documented | <https://docs.snowflake.com/en/sql-reference/operators-arithmetic> | "The scale for the output is the largest scale of the inputs." One more digit before the point | 2026-12-29 |
| `multiply` | documented | <https://docs.snowflake.com/en/sql-reference/operators-arithmetic> | "adding the number of digits in the scale of both inputs, up to a maximum threshold of 12 digits". Whether the rest is rounded or cut is not documented, so the bound covers both | 2026-12-29 |
| `divide` | documented | <https://docs.snowflake.com/en/sql-reference/operators-arithmetic> | "Snowflake rounds the output (rather than truncating the output)." The scale is `max(S1, min(S1 + 6, 12))` | 2026-12-29 |
| `divide` | documented | <https://docs.snowflake.com/en/sql-reference/functions/div0> | "Unlike the division operator, DIV0 returns a 0 (rather than reporting an error) when the divisor is 0." | 2026-12-29 |
| `remainder` | documented | <https://docs.snowflake.com/en/sql-reference/functions/mod> | "the remainder from truncation-based division (rounding toward zero)". What a zero divisor gives is not documented, and the portable language leaves it open | 2026-12-29 |
| `double-arithmetic` | documented | <https://docs.snowflake.com/en/sql-reference/operators-arithmetic> | "Floating-point data types (FLOAT, DOUBLE, REAL, and so on) utilize 8-byte doubles." | 2026-12-29 |
| `round` | documented | <https://docs.snowflake.com/en/sql-reference/functions/round> | "By default, half-points are rounded away from zero for decimals." The digits are always a literal. The precision of the result is not documented, so it is cast | 2026-12-29 |
| `trunc` | documented | <https://docs.snowflake.com/en/sql-reference/functions/trunc> | "Truncation is performed towards 0, not towards the smaller number." | 2026-12-29 |
| `floor` | documented | <https://docs.snowflake.com/en/sql-reference/functions/floor> | "When negative numbers are rounded down, the value is further from 0." | 2026-12-29 |
| `ceil` | documented | <https://docs.snowflake.com/en/sql-reference/functions/ceil> | "When negative numbers are rounded up, the value is closer to 0." | 2026-12-29 |
| `sign` | documented | <https://docs.snowflake.com/en/sql-reference/functions/sign> | "-1 if the argument is negative." "1 if it is positive." "0 if it is 0." What it gives for null is not documented | 2026-12-29 |
| `abs` | documented | <https://docs.snowflake.com/en/sql-reference/functions/abs> | "Returns the absolute value of a numeric expression." The type is not documented, so it is cast | 2026-12-29 |
| `coalesce` | documented | <https://docs.snowflake.com/en/sql-reference/functions/coalesce> | "Returns the first non-NULL expression among its arguments, or NULL if all its arguments are NULL." | 2026-12-29 |
| `number-text` | documented | <https://docs.snowflake.com/en/sql-reference/sql-format-models> | `TM9` "prints the number as an integer or decimal fraction, based on the value of the number." Only whole numbers are written so, because warehouses differ in the zeros of a fraction | 2026-12-29 |
| `date-text` | documented | <https://docs.snowflake.com/en/sql-reference/functions/to_char> | "For NULL input, the output is NULL." The format is always given, because the default is a session parameter | 2026-12-29 |
| `timestamp-parts` | documented | <https://docs.snowflake.com/en/sql-reference/functions/to_date> | "The DATE portion of the TIMESTAMP value is extracted." | 2026-12-29 |
| `timestamp-parts` | documented | <https://docs.snowflake.com/en/sql-reference/functions/to_time> | "The function returns the time portion of the input value." | 2026-12-29 |
| `try-cast` | documented | <https://docs.snowflake.com/en/sql-reference/functions/try_cast> | "Only works for string expressions." So it is written as `CAST`, and only where that cannot fail | 2026-12-29 |
| `concat` | documented | <https://docs.snowflake.com/en/sql-reference/functions/concat> | "If any input value is NULL, the function returns NULL." `||` is its other form | 2026-12-29 |
| `date-formats` | open | - | Whether the words of a format mean the same. The portable language calls them experimental | - |
