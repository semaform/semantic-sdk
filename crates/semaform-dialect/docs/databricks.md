# What the SQL for Databricks rests on

The rules rest on the documentation of Databricks, and for two of them on the source of Apache Spark.
**A SQL warehouse has run the test cases once**, on 2026-12-30: see [The run](#the-run). That was one
version of Databricks SQL, and small tables.

Each rule has a state, which decides whether SQL is written:

| State | Needs |
|---|---|
| documented | A page that was read, with a short quote for each point that a result depends on |
| shown | An example on the page that depends on it, where no sentence says it. The row gives the example |
| documented for Spark | The same from Apache Spark, where the pages of Databricks say nothing and do not disagree: in 3.5.2, on which the lowest runtime is built, and in 4.1.1. Only for the digits of a `DECIMAL`, and the row that `PERCENTILE_DISC` takes |
| run | [The run](#the-run) agrees with what the row says, or the row says where it does not. It can stand next to one of the others |
| refused | The run showed that Databricks does something else than is needed. Nothing is written |
| open | Nothing is written. The table says what is missing |

A rule can have several rows. It is open if one of them is. The tests compare this table with
`tests/cases/databricks.tsv`: a case that rests on an open rule has to be a refusal.

| Rule | State | Page | Quote, or what is missing | Read |
|---|---|---|---|---|
| `names` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-identifiers> | "Use `` ` `` to escape `` ` `` itself." "Any character from the Unicode character set." "Identifiers are case-insensitive when referenced." | 2026-12-29 |
| `names` | documented | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-names> | "Object names cannot exceed 255 characters." Control characters are not allowed | 2026-12-29 |
| `strings` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/data-types/string-type> | `\n`, `\r`, `\t` and `\\` are listed. For any other: "skip the slash and leave the character as is". `'O\'Connell'` is the example of a quote. Texts next to each other are joined, so `''` is never written for a quote | 2026-12-29 |
| `numbers` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/cast> | "sourceExpr is read as a literal value of the targetType." Every literal gets the digits that it needs | 2026-12-29 |
| `number-casts` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/cast> | "the result is sourceExpr rounded to a fit the available scale of targetType." "If the value is outside the range of targetType, Databricks raises CAST_OVERFLOW." In the run the error was `NUMERIC_VALUE_OUT_OF_RANGE`. How a half is rounded is not said, so only the last digit of a product or quotient depends on it, and its bound covers both | 2026-12-29 |
| `double-casts` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/data-types/double-type> | "Represents 8-byte double-precision floating point numbers." So 15 digits are kept | 2026-12-29 |
| `booleans` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/data-types/boolean-type> | "The type supports true and false values. A BOOLEAN can be NULL as well." | 2026-12-29 |
| `nulls` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/data-types/null-type> | "The only value the VOID type can hold is NULL." | 2026-12-29 |
| `nulls` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-null-semantics> | "Null intolerant expressions return NULL when one or more arguments of expression are NULL". This is used for operators. For functions it is not, because `GREATEST` differs | 2026-12-29 |
| `digits` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-ansi-compliance> | With ANSI mode, "it throws an arithmetic exception at runtime" if a result has no room | 2026-12-29 |
| `digits` | documented for Spark, run | <https://github.com/apache/spark/blob/v3.5.2/sql/catalyst/src/main/scala/org/apache/spark/sql/catalyst/expressions/arithmetic.scala> | The digits of `+`, `-`, `*`, `/` and `%`, such as `val scale = max(DecimalType.MINIMUM_ADJUSTED_SCALE, s1 + p2 + 1)`, and `Decimal.ROUND_HALF_UP`. The same in 3.5.2 and 4.1.1. Needs `spark.sql.decimalOperations.allowPrecisionLoss`, which is on by default | 2026-12-29 |
| `digits` | documented for Spark, run | <https://github.com/apache/spark/blob/v3.5.2/sql/api/src/main/scala/org/apache/spark/sql/types/DecimalType.scala> | Past 38 digits: `val adjustedScale = Math.max(MAX_PRECISION - intDigits, minScaleValue)`. The same in 3.5.2 and 4.1.1 | 2026-12-29 |
| `signs` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/minussignunary> | "The result type matches the argument type." "For integral numeric types the function can raise an ARITHMETIC_OVERFLOW error." So an integer is cast first | 2026-12-29 |
| `comparisons` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/eqsign> | "Returns true if expr1 equals expr2, or false otherwise." Both sides have the same type, or are integers | 2026-12-29 |
| `comparisons` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-null-semantics> | "The result of these operators is unknown or NULL when one of the operands or both the operands are unknown or NULL." | 2026-12-29 |
| `logic` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-null-semantics> | The page has tables with null for `AND`, `OR` and `NOT`. Every operand that is an operator has parentheses | 2026-12-29 |
| `is-null` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/isnullop> | "If not is specified this operator is a synonym for isnotnull(expr). Otherwise the operator is a synonym for isnull(expr)." | 2026-12-29 |
| `is-distinct` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/isdistinct> | "Tests whether the arguments have different values where NULLs are considered as comparable values." | 2026-12-29 |
| `between` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/between> | "Tests whether expr1 is greater or equal than expr2 and less than or equal to expr3." | 2026-12-29 |
| `in` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-null-semantics> | "TRUE is returned when the non-NULL value in question is found in the list". "UNKNOWN is returned when the value is NULL" | 2026-12-29 |
| `like` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/like> | "The default escape character is the '\'." "It is invalid to escape any other character." "% matches zero or more characters in the input". So each backslash of a pattern is doubled | 2026-12-29 |
| `like` | shown, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/like> | That the pattern covers the whole text: `'Spark' COLLATE UTF8_BINARY_RTRIM like 'Spark '` is false | 2026-12-31 |
| `ilike` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/ilike> | "Returns true if str matches pattern with escape case-insensitively." The escape character is the same | 2026-12-29 |
| `case` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/case> | "Conditions are evaluated in order and only the resN or def which yields the result is executed." "If def is omitted the default is NULL." "The result type matches the least common type of resN and def." | 2026-12-29 |
| `date-literals` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/data-types/date-type> | "If the literal does not represent a proper date Databricks raises an error." Only literals that were checked are written | 2026-12-29 |
| `date-literals` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/data-types/timestamp-ntz-type> | `TIMESTAMP_NTZ timestampString`. Six digits of a second are the default, and more are in Beta, so they are refused | 2026-12-29 |
| `date-casts` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/cast> | "The result is the sourceExpr DATE at 00:00:00hrs." "The result is date portion of the timestamp_ntz sourceExpr." | 2026-12-29 |
| `text-casts` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/cast> | "The result is the literal number with an optional minus-sign and no leading zeros". A date has "the form -YYYY-MM-DD and YYYY-MM-DD respectively". Only whole numbers and dates are written so. A number such as `5.0` is refused, because its text can be `5` or `5.0` | 2026-12-29 |
| `try-cast` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/try_cast> | "If a sourceExpr value cannot fit within the domain of targetType the result is NULL instead of an overflow error." | 2026-12-29 |
| `add` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/plussign> | "If the result overflows the result type, Databricks raises an ARITHMETIC_OVERFLOW" error. The digits are those of `digits` | 2026-12-29 |
| `multiply` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/asterisksign> | "If both multiplier and multiplicand are DECIMAL, the result is DECIMAL." For integers "the result is the larger of the two types", so they are cast first | 2026-12-29 |
| `divide` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/slashsign> | "If both dividend and divisor are DECIMAL, the result is DECIMAL." "In all other cases, a DOUBLE." "If the divisor is 0, Databricks raises a DIVIDE_BY_ZERO error." | 2026-12-29 |
| `remainder` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/percentsign> | "If both dividend and divisor are DECIMAL, the result matches the divisor's type." Spark has another rule, so both have one type. The divisor is made positive | 2026-12-29 |
| `remainder` | run | - | The result has the sign of the dividend. No page says it | 2026-12-30 |
| `floor` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/floor> | "If `expr` is `DECIMAL(p, s)`, returns `DECIMAL(p - s + 1, 0)`." "Returns the largest number not bigger than `expr`". The page does not say what null gives, so there is a guard | 2026-12-29 |
| `ceil` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/ceil> | "Returns the smallest number not smaller than `expr`". The type is that of `FLOOR`. The page does not say what null gives, so there is a guard | 2026-12-29 |
| `round` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/round> | "Returns the rounded `expr` using `HALF_UP` rounding mode." Only for floating point. The page gives no precision for a `DECIMAL`, which is rounded with `FLOOR`. The page does not say what null gives, so there is a guard | 2026-12-29 |
| `sign` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/sign> | "Returns -1.0, 0.0, or 1.0 as `expr` is negative, 0, or positive." It is a `DOUBLE`, so it is cast. The page does not say what null gives, so there is a guard | 2026-12-29 |
| `abs` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/abs> | "A numeric or interval of the same type as `expr`." "For integral numeric types the function can return an ARITHMETIC_OVERFLOW error." So an integer is cast first. The page does not say what null gives, so there is a guard | 2026-12-29 |
| `date-part` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/extract> | "A `DATE`, `TIME`, `TIMESTAMP`, `TIMESTAMP_NTZ`, or `INTERVAL` expression." "If `field` is `SECOND`, a `DECIMAL(8, 6)`. In all other cases, an `INTEGER`." `DAYOFWEEK_ISO` is "Monday(1) to Sunday(7)", without a note about a version. The page does not say what null gives, so there is a guard | 2026-12-29 |
| `date-trunc` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/trunc> | "truncate to the Monday of the week that the date falls in." "A DATE." The page does not say what null gives, so there is a guard | 2026-12-29 |
| `date-add` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/add_months> | "If the result exceeds the number of days of the month the result is rounded down to the end of the month." The page does not say what null gives, so there is a guard | 2026-12-29 |
| `date-add` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/date_add> | "Returns the date `numDays` after `startDate`." "`numDays`: An INTEGER expression." The page does not say what null gives, so there is a guard | 2026-12-31 |
| `date-diff` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/datediff> | `datediff(endDate, startDate)`. "If `endDate` is before `startDate` the result is negative." The page does not say what null gives, so there is a guard | 2026-12-29 |
| `date-diff` | documented | <https://docs.databricks.com/aws/en/sql/language-manual/functions/datediff3> | The form with a unit "counts whole elapsed units", and the portable language counts boundaries. So it is never written | 2026-12-29 |
| `length` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/length> | "The length of string data includes the trailing spaces." "An INTEGER." The page does not say what null gives, so there is a guard | 2026-12-29 |
| `lower-upper` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/lower> | "Returns `expr` with all characters changed to lowercase according to the collation of `expr`." The page does not say what null gives, so there is a guard | 2026-12-29 |
| `trim` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/trim> | "A `STRING` expression with a set of characters to be trimmed." The page does not say what null gives, so there is a guard | 2026-12-29 |
| `trim` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/char> | "Returns the character at the supplied UTF-16 code point." So `CHAR(11)` and `CHAR(12)` are the two that have no escape | 2026-12-29 |
| `left-right` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/left> | "`len`: An INTEGER expression." "If `len` is less than 1, an empty string is returned." The page does not say what null gives, so there is a guard | 2026-12-29 |
| `substr` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/substr> | "`pos` is 1 based." What 0 gives is not said, so the start is a literal from 1. The page does not say what null gives, so there is a guard | 2026-12-29 |
| `replace` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/replace> | `replace(str, search [, replace] )`. The page does not say what null gives, so there is a guard | 2026-12-29 |
| `split-part` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/split_part> | "If `partNum` is beyond the number of parts in `str`: The function returns an empty string." 0 is an error, so the number is a literal from 1. The page does not say what null gives, so there is a guard | 2026-12-29 |
| `position` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/position> | "Returns the position of the first occurrence of `substr` in `str` after position `pos`." What an empty text gives is not said, so the searched text is a literal that is not empty. The page does not say what null gives, so there is a guard | 2026-12-29 |
| `position` | shown, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/position> | That 0 stands for not found: `position('BAR' COLLATE UTF8_BINARY, 'abcbarbar')` is 0 | 2026-12-31 |
| `contains` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/contains> | "If `expr` or `subExpr` are `NULL`, the result is `NULL`." The pages of `STARTSWITH` and `ENDSWITH` say the same | 2026-12-29 |
| `concat` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/pipepipesign> | "Returns the concatenation of `expr1` and `expr2`." | 2026-12-29 |
| `concat` | shown, run | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-null-semantics> | `SELECT concat('John', null)` returns `NULL` | 2026-12-29 |
| `greatest-least` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/greatest> | "Returns the greatest value of all arguments, skipping null values." The portable language wants null, so there is a guard | 2026-12-29 |
| `coalesce` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/coalesce> | "Returns the first non-null argument." "If all arguments are `NULL`, the result is `NULL`." | 2026-12-29 |
| `nullif` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/nullif> | "`NULL` if `expr1` equals to `expr2`, or `expr1` otherwise." The type is not said, so it is cast where it matters | 2026-12-29 |
| `math` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/ln> | "if the argument is out of bounds, the result is `NULL`." So there is a guard that raises an error. The pages of `LOG` and `LOG10` say the same. No page of these functions says what null gives | 2026-12-29 |
| `math` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/sqrt> | "If `expr` is negative the result is `NaN`." The pages of `ASIN` and `ACOS` say the same of numbers out of bounds | 2026-12-29 |
| `math` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/exp> | "Returns `e` to the power of `expr`." "A `DOUBLE`." Likewise, with the same type, "Returns the sine of `expr`.", "Returns the cosine of `expr`.", "Returns the tangent of `expr`.", "Returns the inverse tangent (arctangent) of `expr`.", "Converts `expr` in degrees to radians.", "Converts radians to degrees." and "Returns pi." on the pages of `SIN`, `COS`, `TAN`, `ATAN`, `RADIANS`, `DEGREES` and `PI` | 2026-12-29 |
| `math` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/power> | "Raises `expr1` to the power of `expr2`." "A `DOUBLE`." What a negative number to a fraction gives is not said, so it is an error | 2026-12-29 |
| `math` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/atan2> | `atan2(exprY, exprX)`. "Returns the angle in radians between the positive x-axis of a plane and the point specified by the coordinates (`exprX`, `exprY`)." "A `DOUBLE`." | 2026-12-29 |
| `math` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/log> | `log( [ base , ] expr)`. What base 1 gives is not said, so it is an error | 2026-12-29 |
| `raise-error` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/raise_error> | "The function raises a runtime error with `expr` as the error message." "The `NULL` type." | 2026-12-29 |
| `raise-error` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-datatype-rules> | "NULL can be promoted to any other type." So it can be a branch of a `CASE` whose others are `DOUBLE` | 2026-12-29 |
| `sum` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/sum> | "the result is `DECIMAL(p + min(10, 31-p), s)`". "if the result overflows the result type, Databricks raises an" error. In the run a `DECIMAL(30, 0)` gave a `DECIMAL(38, 0)`, and not one of 31 digits. This crate counts on 31 | 2026-12-29 |
| `sum` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-null-semantics> | "NULL values are ignored from processing by all the aggregate functions." The page lists `MAX`, `MIN`, `SUM` and `AVG` as null without rows | 2026-12-29 |
| `count` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/count> | "Counts all rows for which all `exprN` are not `NULL`." "A `BIGINT`." | 2026-12-29 |
| `min-max` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/min> | "The result type matches the type of the argument." | 2026-12-29 |
| `avg` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/avg> | "Nulls within the group are ignored. If a group is empty or consists only of nulls, the result is `NULL`." Only for floating point | 2026-12-29 |
| `median` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/median> | "In all other cases the result is a `DOUBLE`." "If a group is empty or consists only of nulls, the result is `NULL`." Only for floating point | 2026-12-29 |
| `stddev` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/stddev_samp> | "A `DOUBLE`." What no rows or one row give is not said, on this page and on those of `STDDEV_POP`, `VAR_SAMP` and `VAR_POP`, so there is a guard | 2026-12-29 |
| `percentile` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/percentile_disc> | `percentile_disc ( percentile ) WITHIN GROUP (ORDER BY sortKey [ASC \| DESC] )`. "A numeric expression over which the percentile is computed." "DOUBLE if `percentile` is numeric", so only numbers of 15 digits come back exactly. What no rows give is not said, so there is a guard | 2026-12-29 |
| `percentile-row` | documented for Spark, run | <https://github.com/apache/spark/blob/v3.5.2/sql/catalyst/src/main/scala/org/apache/spark/sql/catalyst/expressions/aggregate/percentiles.scala> | `val position = accumulatedCounts.last._2 * percentile` and `val higher = position.ceil.toLong`, in floating point. The same in 3.5.2 and 4.1.1. Needs `spark.sql.legacy.percentileDiscCalculation`, which is off by default | 2026-12-29 |
| `percentile-cont` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/percentile_cont> | "The aggregate function returns the interpolated percentile within the group of `sortKey`s." "DOUBLE if `percentile` is numeric". What no rows give is not said, so there is a guard | 2026-12-29 |
| `approx-count` | documented | <https://docs.databricks.com/aws/en/sql/language-manual/functions/approx_count_distinct> | "A BIGINT." "Results are accurate within a default value of 5%". What no rows give is not said, so there is a guard | 2026-12-29 |
| `approx-percentile` | documented | <https://docs.databricks.com/aws/en/sql/language-manual/functions/approx_percentile> | "A numeric literal between 0 and 1". The type is not said, so it is cast. What no rows give is not said, so there is a guard | 2026-12-29 |
| `field-types` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/data-types/geography-type> | "GEOGRAPHY columns are not supported as dimensions in metric views". The page of `GEOMETRY` says the same | 2026-12-30 |
| `field-types` | run | - | No page says it of a `VARIANT`, but the view is refused too, also if one of the three types is inside of an `ARRAY`, `STRUCT` or `MAP`. Other types that this crate does not know in full were made and read: an `ARRAY`, `STRUCT` and `MAP` of integers, `BINARY`, and text with another collation | 2026-12-30 |
| `field-types` | documented, run | <https://docs.databricks.com/aws/en/metric-views/yaml-ref> | "String-like metric view fields are always `STRING`, even when the source column is `CHAR` or `VARCHAR`." "Because `CHAR(n)` space-padding is lost, comparisons can return different results." So a `CHAR` is read without the spaces at its end, and is then the same everywhere. In the run it was not padded, a comparison of the column ignored those spaces, and one of anything made of it did not. A `VARCHAR` was like a `STRING` everywhere | 2026-12-31 |
| `measure` | documented, run | <https://docs.databricks.com/aws/en/metric-views/yaml-ref> | "Measures can reference base columns in the source data, earlier-defined fields, or earlier-defined measures." | 2026-12-31 |
| `measure` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/measure> | "A reference to a measure column in a metric view." "A value of the type of `measure_column`." | 2026-12-29 |
| `mixed-types` | open | - | Whether and how operands of different kinds are converted depends on where they stand | - |
| `local-timestamps` | open | - | What a `TIMESTAMP`, which depends on the session's time zone, means in a comparison of the portable language | - |
| `time` | open | - | `TIME` is in Beta, and needs Databricks Runtime 18 | - |
| `current-time` | open | - | Whose day it is. The portable language does not say, and the session's time zone decides | - |
| `measures` | open | - | A Metric View has no name for a measure of its source that the portable language could mean | - |
| `timestamp-hours` | run | - | The hour, minute or second starts at midnight and the whole units since then, which is the same in every session, also where the zone has no such hour. `DATE_TRUNC` is not written: of a `TIMESTAMP_NTZ` gives a `TIMESTAMP` in the zone of the session. In São Paulo it gave 01:00 for 00:30 on 2018-11-04, which had no midnight | 2026-12-30 |
| `timestamp-add` | documented, run | <https://docs.databricks.com/aws/en/sql/language-manual/functions/dateadd> | "If `unit` is `MONTH`, `QUARTER`, or `YEAR` the day portion of the result will be adjusted to result in a valid date." The page only tells of a `TIMESTAMP`. In the run a `TIMESTAMP_NTZ` gave a `TIMESTAMP_NTZ`, the same in every session. A `DATE` gives a `TIMESTAMP`, so it is cast first. The page does not say what null gives, so there is a guard | 2026-12-30 |
| `date-formats` | open | - | Whether the words of a format mean the same. The portable language calls them experimental | - |
| `week-number` | open | - | Which week the first days of a year belong to. The portable language does not say | - |
| `empty-search` | run | - | An empty text is in every text, at place 1, and `REPLACE` of it changes nothing. Not written yet, since the portable language does not say what it means | 2026-12-30 |
| `regexp` | open | - | Whether both have the same pattern language. The portable language names none | - |
| `floor-float` | refused | - | A number without room gives the largest or smallest `BIGINT`, and `NaN` gives 0, both without an error | 2026-12-30 |
| `percentile-fraction` | refused | - | Of the numbers 1 to 100, 0.07 gives 8, and not 7. So do 0.14, 0.28, 0.55 and 0.56 give the next row. Only fractions that cannot do this are written | 2026-12-30 |
| `windows` | open | - | Windows are not written yet | - |

## The run

On 2026-12-30, Databricks SQL 2026.49 was asked to make a Metric View of each of the 285 cases that had
SQL. Each view that was made was read in the five sessions of `tests/cases/databricks-sessions.tsv`. The
scripts are in the repository, in `warehouses/databricks`.

- 283 views were made. All 2,840 results that could be judged were those of `tests/cases/results.tsv`, and
  each session gave the same.
- Databricks refused the views of `name-other` and `count-other`: a dimension cannot be a `VARIANT`. This
  crate has refused such a field since then.
- The rules `approx-count` and `approx-percentile` were not judged, since their results are estimates. On
  the few rows of the tests they gave the exact values.
- It confirmed the sign of a remainder with a negative dividend, and `DIVIDE_BY_ZERO`.
- Four cases were written after that run: `trunc-hour`, `trunc-second`, `dateadd-column` and
  `dateadd-hour`. They ran on the same day in the same sessions, and all their results were right.
- It cannot tell what a function gives for null if the SQL has a guard for that, because the function is
  then never asked.

So the claims of the table were asked directly too, on the same day and in the same sessions, with the
statements in `warehouses/databricks/probes.tsv`. A row has the state `run` if they agreed with it.

- Every function that has a guard for null gives null for it, except `GREATEST` and `LEAST`, as documented.
  `STDDEV_SAMP` and `VAR_SAMP` of one row give null too, and so does every aggregate of no rows but the
  counts, which give 0. The guards stay: a run
  of one version is no promise.
- In two rows Databricks did not do what its page says, and they say so: the error of a cast out of range,
  and the digits of a wide `SUM`. No SQL depends on either.
- Rows that are neither `run`, `refused` nor `open` were not asked: how good an estimate is cannot be
  seen in small tables, and the rest is about SQL that is never written.
- The rows that were read on 2026-12-31 were asked on that day, in the same sessions and version.

## The guard

A Metric View does not keep ANSI mode. In a run on 2026-12-30, in Databricks SQL 2026.49, its
dimensions and measures followed the session that read them. Only its `source` and `filter` kept the
mode in which it was made. So all SQL stands inside of this:

```sql
CASE WHEN TYPEOF(COALESCE(1, '1')) = 'bigint' THEN … ELSE RAISE_ERROR('…') END
```

- With ANSI mode, "The least common type between an INT and STRING is BIGINT", says
  <https://docs.databricks.com/aws/en/sql/language-manual/sql-ref-datatype-rules>, read on
  2026-12-30. Without it the run gave `string`. Neither fails, and any other answer is an error too.
- In the plan of a query that filters, groups and sums, nothing of the guard was left, and the filter
  still reached the scan of the table.
- A query that finds no rows for a dimension gives no rows, and no error.

## What is open

What needs one of these is refused until somebody settles it:

| Rules | What would settle it |
|---|---|
| `mixed-types`, `local-timestamps`, `current-time`, `week-number`, `date-formats`, `regexp` | A rule in the portable language |
| `time` | A release of the type |
| `measures` | A way to name a measure of the source in a Metric View |
| `windows` | Rules for windows in this crate |

## What the caller has to make sure of

The crate sees neither the session nor the view. The SQL is only right if:

1. ANSI mode is on when the view is made, and its `source` and `filter`, which this crate does not
   write, are right in that mode. A reader without the mode gets an error from the guard. Without
   the guard, dividing by zero and running out of digits would give null, and `COALESCE(a / b, 0)`
   would be 0.
2. The runtime is Databricks Runtime 16.4 or later.
3. The default collation of the schema is `UTF8_BINARY`.
4. A column of text has the collation `UTF8_BINARY`. Any other is `Type::Other`.
5. No two names differ only in case, and no field has the name of a column of the source.
6. A field or measure is defined before those that use it.
7. A field whose `Error` is not `None` is not used for grouping, or as a key.
8. `spark.sql.decimalOperations.allowPrecisionLoss` is on, and
   `spark.sql.parser.escapedStringLiterals` and `spark.sql.legacy.percentileDiscCalculation` are
   off, as by default, when the view is made and when it is queried. `PERCENTILE_DISC(0.9)` of 1,
   2, 3 and 4 has to be 4: the old way of counting gives 3. A percentile has at most 10^12 rows in
   a group.
9. What `semaform-expr` says about values, keys and joins holds, and a declared `datatype` is
   compared with `Rendered::result`.

## Sessions

A view is queried by sessions with any of these parameters, and its results must not depend on
them. `tests/cases/databricks-sessions.tsv` has the values to try in a workspace. The names, and
that a session can set them, are from <https://docs.databricks.com/aws/en/sql/language-manual/parameters/timezone>
and <https://docs.databricks.com/aws/en/sql/language-manual/parameters/ansi_mode>, read on 2026-12-29.

| Parameter | What would depend on it | What is written instead |
|---|---|---|
| `TIMEZONE` | The current day and time, and every `TIMESTAMP`. Midnight can be missing, as in São Paulo on 2018-11-04 | Only `DATE` and `TIMESTAMP_NTZ` are calculated with |
| `ANSI_MODE` | Whether dividing by zero and running out of digits are errors | The guard, which is an error if it is not `TRUE` |
