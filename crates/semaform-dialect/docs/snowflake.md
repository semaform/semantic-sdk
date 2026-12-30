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
| `strings` | documented | <https://docs.snowflake.com/en/sql-reference/data-types-text> | Two single quotes stand for one, and `\\` for a backslash. `\n` and `\r` are line breaks, `\t` is a tab and `\f` a form feed. `\x` takes two hexadecimal digits, so `\x0b` is a vertical tab | 2026-12-30 |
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
| `local-timestamps` | open | <https://docs.snowflake.com/en/sql-reference/data-types-datetime> | How two `TIMESTAMP_LTZ` are compared. All operations are "performed in the current session's time zone" | 2026-12-30 |
| `offset-timestamps` | open | - | What `CASE` and functions do with values of different offsets | - |
| `current-time` | open | - | Whose day it is. The portable language does not say, and the session's time zone decides in Snowflake | - |
| `measures` | open | - | A Semantic View has no name for a measure of its source | - |
| `add` | documented | <https://docs.snowflake.com/en/sql-reference/operators-arithmetic> | "The scale for the output is the largest scale of the inputs." One more digit before the point | 2026-12-29 |
| `multiply` | documented | <https://docs.snowflake.com/en/sql-reference/operators-arithmetic> | "adding the number of digits in the scale of both inputs, up to a maximum threshold of 12 digits". Whether the rest is rounded or cut is not documented, so the bound covers both | 2026-12-29 |
| `divide` | documented | <https://docs.snowflake.com/en/sql-reference/operators-arithmetic> | "Snowflake rounds the output (rather than truncating the output)." The scale is `max(S1, min(S1 + 6, 12))` | 2026-12-29 |
| `divide` | documented | <https://docs.snowflake.com/en/sql-reference/functions/div0> | "Unlike the division operator, DIV0 returns a 0 (rather than reporting an error) when the divisor is 0." | 2026-12-29 |
| `remainder` | documented | <https://docs.snowflake.com/en/sql-reference/functions/mod> | "the remainder from truncation-based division (rounding toward zero)". "Returns either an integer or a fixed-point decimal number." How many digits it has is not documented, so it is cast where that matters. What a zero divisor gives is not documented, and the portable language leaves it open | 2026-12-30 |
| `double-arithmetic` | documented | <https://docs.snowflake.com/en/sql-reference/operators-arithmetic> | "Floating-point data types (FLOAT, DOUBLE, REAL, and so on) utilize 8-byte doubles." | 2026-12-29 |
| `round` | documented | <https://docs.snowflake.com/en/sql-reference/functions/round> | "By default, half-points are rounded away from zero for decimals." "If either the `_input_expr_` or the `_scale_expr_` is NULL, the function returns NULL." The digits are always a literal. The precision of the result is only said to be large enough, so it is cast | 2026-12-30 |
| `trunc` | documented | <https://docs.snowflake.com/en/sql-reference/functions/trunc> | "Truncation is performed towards 0, not towards the smaller number." "If either the `_input_expr_` or the `_scale_expr_` is NULL, then the result is NULL." | 2026-12-30 |
| `floor` | documented | <https://docs.snowflake.com/en/sql-reference/functions/floor> | "When negative numbers are rounded down, the value is further from 0." "If either the `_input_expr_` or the `_scale_expr_` is NULL, then the result is NULL." | 2026-12-30 |
| `ceil` | documented | <https://docs.snowflake.com/en/sql-reference/functions/ceil> | "When negative numbers are rounded up, the value is closer to 0." "If either the `_input_expr_` or the `_scale_expr_` is NULL, then the result is NULL." | 2026-12-30 |
| `sign` | documented | <https://docs.snowflake.com/en/sql-reference/functions/sign> | "-1 if the argument is negative." "1 if it is positive." "0 if it is 0." What it gives for null is not documented | 2026-12-29 |
| `abs` | documented | <https://docs.snowflake.com/en/sql-reference/functions/abs> | "Returns the absolute value of a numeric expression." The type is not documented, so it is cast | 2026-12-29 |
| `coalesce` | documented | <https://docs.snowflake.com/en/sql-reference/functions/coalesce> | "Returns the first non-NULL expression among its arguments, or NULL if all its arguments are NULL." | 2026-12-29 |
| `number-text` | documented | <https://docs.snowflake.com/en/sql-reference/sql-format-models> | `TM9` "prints the number as an integer or decimal fraction, based on the value of the number." Only whole numbers are written so, because warehouses differ in the zeros of a fraction. That includes a number such as `5.0`, whose text can be `5` or `5.0` | 2026-12-29 |
| `date-text` | documented | <https://docs.snowflake.com/en/sql-reference/functions/to_char> | "For NULL input, the output is NULL." The format is always given, because the default is a session parameter | 2026-12-29 |
| `timestamp-parts` | documented | <https://docs.snowflake.com/en/sql-reference/functions/to_date> | "The DATE portion of the TIMESTAMP value is extracted." | 2026-12-29 |
| `timestamp-parts` | documented | <https://docs.snowflake.com/en/sql-reference/functions/to_time> | "The function returns the time portion of the input value." | 2026-12-29 |
| `try-cast` | documented | <https://docs.snowflake.com/en/sql-reference/functions/try_cast> | "Only works for string expressions." So it is written as `CAST`, and only where that cannot fail | 2026-12-29 |
| `concat` | documented | <https://docs.snowflake.com/en/sql-reference/functions/concat> | "If any input value is NULL, the function returns NULL." `||` is its other form | 2026-12-29 |
| `date-formats` | open | - | Whether the words of a format mean the same. The portable language calls them experimental | - |
| `date-part` | documented | <https://docs.snowflake.com/en/sql-reference/functions/date_part> | "Returns a value of NUMBER data type." No part for milliseconds is listed. What it gives for null is not documented | 2026-12-29 |
| `day-of-week` | documented | <https://docs.snowflake.com/en/sql-reference/functions/year> | "The DAYOFWEEKISO function returns `6` because the first day of the week using ISO semantics is Monday." The day was a Saturday | 2026-12-29 |
| `date-trunc` | documented | <https://docs.snowflake.com/en/sql-reference/functions/date_trunc> | "The returned value is the same type as the input value." Weeks depend on a session parameter, so they are calculated from the day | 2026-12-29 |
| `date-add` | documented | <https://docs.snowflake.com/en/sql-reference/functions/dateadd> | For a date, days and larger give "a DATE value", and smaller parts "a TIMESTAMP_NTZ value" | 2026-12-29 |
| `date-diff` | documented | <https://docs.snowflake.com/en/sql-reference/functions/datediff> | "Smaller units are not used, so values are not rounded." "Returns NULL if any argument is NULL." Weeks depend on a session parameter, so they are calculated from the day | 2026-12-29 |
| `length` | documented | <https://docs.snowflake.com/en/sql-reference/functions/length> | "the number of characters, and UTF-8 characters are counted as a single character" | 2026-12-29 |
| `lower-upper` | documented | <https://docs.snowflake.com/en/sql-reference/functions/lower> | It returns "VARCHAR". What it gives for null is only shown in an example | 2026-12-29 |
| `trim` | documented | <https://docs.snowflake.com/en/sql-reference/functions/trim> | "If no characters are specified, only blank spaces are removed." "If either argument is NULL, returns NULL." So the six whitespace characters of ASCII are given | 2026-12-29 |
| `left-right` | documented | <https://docs.snowflake.com/en/sql-reference/functions/left> | "LEFT(STR, N) is equivalent to SUBSTR(STR, 1, N)." "If any of the inputs are NULL, NULL is returned." | 2026-12-29 |
| `substr` | documented | <https://docs.snowflake.com/en/sql-reference/functions/substr> | "If any of the inputs are NULL, NULL is returned." "If 0 is specified, it is treated as 1." So the start is a literal from 1 | 2026-12-29 |
| `replace` | documented | <https://docs.snowflake.com/en/sql-reference/functions/replace> | "If any of the arguments is a NULL, the result is also a NULL." | 2026-12-29 |
| `split-part` | documented | <https://docs.snowflake.com/en/sql-reference/functions/split_part> | "If any argument is NULL, the function returns NULL." "If the `_partNumber_` is 0, it is treated as 1." So the number is a literal from 1 | 2026-12-29 |
| `position` | documented | <https://docs.snowflake.com/en/sql-reference/functions/position> | "If any argument is NULL, the function returns NULL." "If the string or binary value is not found, the function returns `0`." | 2026-12-29 |
| `contains` | documented | <https://docs.snowflake.com/en/sql-reference/functions/contains> | "Returns NULL if either input expression is NULL." The pages of `STARTSWITH` and `ENDSWITH` say the same. What an empty text gives is not documented, so the searched text is a literal that is not empty | 2026-12-29 |
| `math` | documented | <https://docs.snowflake.com/en/sql-reference/functions/log> | "If `_expr_` is less than or equal to 0, an error is returned." The first argument is the base. The pages of these functions give a `FLOAT`, and do not say what they give for null | 2026-12-29 |
| `atan2` | documented | <https://docs.snowflake.com/en/sql-reference/functions/atan2> | "If either argument is NULL, the returned value is NULL." | 2026-12-29 |
| `pi` | documented | <https://docs.snowflake.com/en/sql-reference/functions/pi> | "Returns the value of pi as a floating-point value." | 2026-12-29 |
| `greatest-least` | documented | <https://docs.snowflake.com/en/sql-reference/functions/greatest> | "The first argument determines the return type." "If any argument is NULL, returns NULL." The page of `LEAST` says the same | 2026-12-29 |
| `iff` | documented | <https://docs.snowflake.com/en/sql-reference/functions/iff> | It returns the last one "if the condition is not true (that is, if it is false or NULL)." | 2026-12-29 |
| `nullif` | documented | <https://docs.snowflake.com/en/sql-reference/functions/nullif> | "Returns NULL if `_expr1_` is equal to `_expr2_`, otherwise returns `_expr1_`." | 2026-12-29 |
| `null-guard` | documented | <https://docs.snowflake.com/en/sql-reference/functions/case> | "If no ELSE clause is present, and no matches are found, then the result is NULL." Used where a page does not say what null gives | 2026-12-29 |
| `week-number` | open | - | Which week the first days of a year belong to. The portable language does not say | - |
| `empty-search` | open | - | What an empty text to search for gives in `REPLACE` and `CONTAINS` | - |
| `regexp` | open | - | Whether both have the same pattern language. The portable language names none | - |
| `windows` | open | - | Windows are not written yet | - |
| `count` | documented | <https://docs.snowflake.com/en/sql-reference/functions/count> | "Returns either the number of non-NULL records for the specified columns, or the total number of records." It returns a `NUMBER`, without its digits. It "treats JSON null (VARIANT NULL) as SQL NULL." | 2026-12-29 |
| `min-max` | documented | <https://docs.snowflake.com/en/sql-reference/functions/min> | "NULL values are ignored unless all the records are NULL, in which case a NULL value is returned." The type is that of the input. The page of `MAX` says the same | 2026-12-29 |
| `avg` | documented | <https://docs.snowflake.com/en/sql-reference/functions/avg> | "Returns the average of non-NULL records. If all records inside a group are NULL, the function returns NULL." The scale for a `NUMBER` is not documented, so only floating point uses it | 2026-12-29 |
| `median` | documented | <https://docs.snowflake.com/en/sql-reference/functions/median> | "Returns a FLOAT or DECIMAL (fixed-point) number, depending upon the input." "If the number of non-NULL values is 0, this returns NULL." | 2026-12-29 |
| `stddev` | documented | <https://docs.snowflake.com/en/sql-reference/functions/stddev> | "Returns the sample standard deviation (square root of sample variance) of non-NULL values." "For single-record inputs, STDDEV and STDDEV_SAMP both return NULL." "If all records inside a group are NULL, this function returns NULL." It returns a `DOUBLE` | 2026-12-30 |
| `stddev` | documented | <https://docs.snowflake.com/en/sql-reference/functions/stddev_pop> | "Returns the population standard deviation (square root of variance) of non-NULL values." | 2026-12-29 |
| `percentile` | documented | <https://docs.snowflake.com/en/sql-reference/functions/percentile_disc> | "The returned value is that whose row has the smallest CUME_DIST value that is greater than or equal to the given percentile." "NULL values are ignored in the calculation." The type is not documented, so it is cast where it matters | 2026-12-29 |
| `approx-count` | documented | <https://docs.snowflake.com/en/sql-reference/functions/approx_count_distinct> | "Uses HyperLogLog to return an approximation of the distinct cardinality of the input." | 2026-12-29 |
| `approx-percentile` | documented | <https://docs.snowflake.com/en/sql-reference/functions/approx_percentile> | "A constant real value greater than or equal to 0.0 and less than 1.0." "The output is returned as a DOUBLE value." | 2026-12-29 |
| `percentile-order` | open | - | Whether `PERCENTILE_DISC` takes `DESC`. The page does not show it | - |
| `percentile-cont` | open | - | The type of the result | - |
| `approx-nulls` | open | - | What `APPROX_COUNT_DISTINCT` of one expression and `APPROX_PERCENTILE` do with nulls, which `FILTER` would make of other rows. The page of the first says it only for `*` | - |
| `sum` | documented | <https://docs.snowflake.com/en/sql-reference/functions/sum> | "Returns the sum of non-NULL records for expr." "Numeric values are summed into an equivalent or larger data type." The type is not documented further, so it is cast where it matters | 2026-12-29 |

## What is open

What needs one of these is refused until somebody settles it:

| Rules | What would settle it |
|---|---|
| `mixed-types`, `local-timestamps`, `offset-timestamps`, `empty-search`, `percentile-order`, `percentile-cont`, `approx-nulls` | A run in an account |
| `current-time`, `week-number`, `date-formats`, `regexp` | A rule in the portable language |
| `measures` | A way to name a measure of the source in a Semantic View |
| `windows` | Rules for windows in this crate |

A run also has to confirm the documented rules. Then their state becomes `run`.

## Sessions

A view is queried by sessions with any of these parameters, and its results must not depend on
them. `tests/cases/snowflake-sessions.tsv` has the values to try in an account. The names, and
that a session can set them, are from <https://docs.snowflake.com/en/sql-reference/parameters>,
read on 2026-12-29 in a summary of the page. Compare them with `SHOW PARAMETERS` before a run.

| Parameter | What would depend on it | What is written instead |
|---|---|---|
| `TIMEZONE` | The current day and time | Nothing: they are refused |
| `WEEK_START` | `DATE_TRUNC` and `DATEDIFF` of weeks, `DAYOFWEEK` | `DAYOFWEEKISO` and days |
| `WEEK_OF_YEAR_POLICY` | The number of a week | Nothing: it is refused |
| `DATE_INPUT_FORMAT`, `TIME_INPUT_FORMAT`, `TIMESTAMP_INPUT_FORMAT` | How text is read | A format in each conversion of a literal. Other text is refused |
| `DATE_OUTPUT_FORMAT`, `TIME_OUTPUT_FORMAT`, `TIMESTAMP_OUTPUT_FORMAT`, `TIMESTAMP_NTZ_OUTPUT_FORMAT` | How a value becomes text | `TO_CHAR` with a format for dates. The others are refused |
| `TIMESTAMP_TYPE_MAPPING` | What `TIMESTAMP` stands for | `TIMESTAMP_NTZ` |
| `DEFAULT_NULL_ORDERING` | Where nulls are sorted | Nothing depends on it: percentiles ignore nulls |
