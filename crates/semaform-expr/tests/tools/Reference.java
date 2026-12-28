import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Random;
import java.util.Set;
import java.util.stream.Collectors;
import org.antlr.v4.runtime.BaseErrorListener;
import org.antlr.v4.runtime.CharStreams;
import org.antlr.v4.runtime.CommonTokenStream;
import org.antlr.v4.runtime.ParserRuleContext;
import org.antlr.v4.runtime.RecognitionException;
import org.antlr.v4.runtime.Recognizer;
import org.antlr.v4.runtime.Token;

/**
 * Prints what the parser generated from the reference grammar makes of each expression:
 * OK or BAD, the text with JSON escapes, and the tree in the form of our `Debug`.
 *
 * Run it through record_reference.sh. With no arguments it reads expressions from
 * standard input, one per line. With files it reads those, and adds mutations of each
 * expression and random POSITION calls.
 */
public class Reference {
  static final long SEED = 7;
  static final int MUTATIONS = 20;
  static final int ATTEMPTS = 200;
  static final int POSITIONS = 2000;
  static final int LONGEST = 240;

  static final PrintStream OUT = new PrintStream(System.out, false, StandardCharsets.UTF_8);
  static boolean failed;

  public static void main(String[] files) throws Exception {
    if (files.length == 0) {
      var in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
      for (String line = in.readLine(); line != null; line = in.readLine()) {
        print(line);
      }
    } else {
      record(files);
    }
    OUT.flush();
  }

  static void record(String[] files) throws Exception {
    Set<String> all = new LinkedHashSet<>();
    for (String file : files) {
      for (String line : Files.readAllLines(Path.of(file))) {
        if (!line.isBlank() && !line.startsWith("#")) {
          all.add(line);
        }
      }
    }
    var random = new Random(SEED);
    var originals = List.copyOf(all);
    var words = words();
    // By their tokens, so that none differs from another only in its spaces.
    Set<List<String>> known = new LinkedHashSet<>();
    originals.forEach(text -> known.add(tokens(text)));
    for (String text : originals) {
      if (text.length() > LONGEST) {
        continue;
      }
      int left = MUTATIONS;
      for (int i = 0; i < ATTEMPTS && left > 0; i++) {
        String mutation = mutate(text, words, random);
        if (known.add(tokens(mutation)) && all.add(mutation)) {
          left--;
        }
      }
    }
    int before = all.size();
    while (all.size() < before + POSITIONS) {
      String text = position(random);
      if (text.length() <= LONGEST) {
        all.add(text);
      }
    }
    all.forEach(Reference::print);
  }

  /** Every keyword and symbol of the grammar, and one of each other token. */
  static List<String> words() {
    var words = new ArrayList<String>(List.of("a", "\"b\"", "1", "'c'", "#"));
    var vocabulary = OssieExpressionLexer.VOCABULARY;
    for (int type = 1; type <= vocabulary.getMaxTokenType(); type++) {
      String literal = vocabulary.getLiteralName(type);
      if (literal != null) {
        words.add(literal.substring(1, literal.length() - 1));
      }
    }
    return words;
  }

  /** The tokens without spaces and comments, and the characters that are no token. */
  static List<String> tokens(String text) {
    var tokens = new ArrayList<String>();
    int end = 0;
    for (Token token : lexer(text).getAllTokens()) {
      int start = text.offsetByCodePoints(0, token.getStartIndex());
      if (start > end) {
        tokens.add(text.substring(end, start));
      }
      end = text.offsetByCodePoints(0, token.getStopIndex() + 1);
      if (token.getChannel() == Token.DEFAULT_CHANNEL) {
        tokens.add(token.getText());
      }
    }
    if (end < text.length()) {
      tokens.add(text.substring(end));
    }
    return tokens;
  }

  /** The text with one token deleted, repeated, swapped, replaced or inserted. */
  static String mutate(String text, List<String> words, Random random) {
    var tokens = tokens(text);
    if (tokens.isEmpty()) {
      return words.get(random.nextInt(words.size()));
    }
    int at = random.nextInt(tokens.size());
    String word = words.get(random.nextInt(words.size()));
    switch (random.nextInt(5)) {
      case 0 -> tokens.remove(at);
      case 1 -> tokens.add(at, tokens.get(at));
      case 2 -> Collections.swap(tokens, at, random.nextInt(tokens.size()));
      case 3 -> tokens.set(at, word);
      default -> tokens.add(at, word);
    }
    return String.join(" ", tokens);
  }

  // Random POSITION calls, valid or not, with many ways to choose the IN.

  static String pick(Random random, String... from) {
    return from[random.nextInt(from.length)];
  }

  static String position(Random random) {
    var text = new StringBuilder("POSITION(").append(expr(random, 2));
    for (int i = random.nextInt(3); i > 0; i--) {
      text.append(" IN ").append(random.nextBoolean() ? items(random, 1) : expr(random, 1));
    }
    return text.append(random.nextInt(10) == 0 ? ") OVER ()" : ")").toString();
  }

  static String expr(Random random, int depth) {
    var text = new StringBuilder(predicate(random, depth));
    for (int i = random.nextInt(3); i > 0; i--) {
      text.append(pick(random, " AND ", " OR ")).append(predicate(random, depth));
    }
    return text.toString();
  }

  static String predicate(Random random, int depth) {
    String left = value(random, depth);
    int kind = random.nextInt(20);
    if (kind < 11) {
      String in = random.nextInt(4) == 0 ? " NOT IN " : " IN ";
      return left + in + (random.nextInt(3) == 0 ? value(random, depth) : items(random, depth));
    } else if (kind < 13) {
      return left + " = " + value(random, depth);
    } else if (kind < 15) {
      return left + " BETWEEN " + value(random, depth) + " AND " + value(random, depth);
    } else if (kind < 16) {
      return "NOT " + predicate(random, depth);
    }
    return left;
  }

  static String items(Random random, int depth) {
    String more = random.nextInt(4) == 0 ? ", " + value(random, depth - 1) : "";
    return "(" + value(random, depth - 1) + more + ")";
  }

  static String value(Random random, int depth) {
    int kind = random.nextInt(20);
    if (kind < 10 || depth <= 0) {
      return pick(random, "x", "y", "z", "a", "b");
    } else if (kind < 15) {
      return "(" + expr(random, depth - 1) + ")";
    } else if (kind < 18) {
      return value(random, depth - 1) + " + " + value(random, depth - 1);
    } else if (kind < 19) {
      return "CASE WHEN a IN (1) THEN b END";
    }
    return "POSITION(" + expr(random, depth - 1) + ")";
  }

  static OssieExpressionLexer lexer(String text) {
    var lexer = new OssieExpressionLexer(CharStreams.fromString(text));
    listen(lexer);
    return lexer;
  }

  static void listen(Recognizer<?, ?> recognizer) {
    recognizer.removeErrorListeners();
    recognizer.addErrorListener(
        new BaseErrorListener() {
          @Override
          public void syntaxError(
              Recognizer<?, ?> source,
              Object symbol,
              int line,
              int column,
              String message,
              RecognitionException error) {
            failed = true;
          }
        });
  }

  /** The rule `expression` ends with EOF, so text left over is an error too. */
  static void print(String text) {
    failed = false;
    var parser = new OssieExpressionParser(new CommonTokenStream(lexer(text)));
    listen(parser);
    var tree = parser.expression();
    String shown = failed ? "" : show(tree.expr());
    OUT.println((failed ? "BAD" : "OK") + "\t" + escape(text) + "\t" + escape(shown));
  }

  static String escape(String text) {
    var escaped = text.replace("\\", "\\\\").replace("\t", "\\t");
    return escaped.replace("\n", "\\n").replace("\r", "\\r");
  }

  static String list(String name, Object... parts) {
    var text = new StringBuilder("(").append(name);
    for (Object part : parts) {
      if (part != null) {
        text.append(' ').append(part);
      }
    }
    return text.append(')').toString();
  }

  static String all(List<? extends ParserRuleContext> parts) {
    return parts.stream().map(Reference::show).collect(Collectors.joining(" "));
  }

  static String not(Object negated, String name) {
    return negated == null ? name : "not_" + name;
  }

  static String lower(Token token) {
    return token.getText().toLowerCase(Locale.ROOT);
  }

  static String binary(String name, ParserRuleContext left, ParserRuleContext right) {
    return list(name, show(left), show(right));
  }

  /** Without the last parenthesis of what an operator of the same kind gave. */
  static String open(String shown) {
    return shown.substring(0, shown.length() - 1);
  }

  static String show(ParserRuleContext tree) {
    return switch (tree) {
      case OssieExpressionParser.ComparisonExprContext it ->
          binary(it.op.getText().replace("!=", "<>"), it.valueExpr(0), it.valueExpr(1));
      case OssieExpressionParser.BetweenExprContext it ->
          list(not(it.NOT(), "between"), all(it.valueExpr()));
      case OssieExpressionParser.InListExprContext it ->
          list(not(it.NOT(), "in"), all(it.valueExpr()));
      case OssieExpressionParser.LikeExprContext it ->
          list(not(it.NOT(), lower(it.op)), all(it.valueExpr()));
      case OssieExpressionParser.IsNullExprContext it ->
          list(not(it.NOT(), "null"), show(it.valueExpr()));
      case OssieExpressionParser.IsDistinctFromExprContext it ->
          list(not(it.NOT(), "distinct"), all(it.valueExpr()));
      case OssieExpressionParser.NotExprContext it -> list("not", show(it.expr()));
      case OssieExpressionParser.AndExprContext it ->
          it.expr(0) instanceof OssieExpressionParser.AndExprContext
              ? open(show(it.expr(0))) + " " + show(it.expr(1)) + ")"
              : binary("and", it.expr(0), it.expr(1));
      case OssieExpressionParser.OrExprContext it ->
          it.expr(0) instanceof OssieExpressionParser.OrExprContext
              ? open(show(it.expr(0))) + " " + show(it.expr(1)) + ")"
              : binary("or", it.expr(0), it.expr(1));
      case OssieExpressionParser.UnaryValueContext it ->
          list(it.op.getText().equals("-") ? "minus" : "plus", show(it.valueExpr()));
      case OssieExpressionParser.MultiplicativeValueContext it ->
          chain(it.valueExpr(0), it.op, it.valueExpr(1), it.getClass());
      case OssieExpressionParser.AdditiveValueContext it ->
          chain(it.valueExpr(0), it.op, it.valueExpr(1), it.getClass());
      case OssieExpressionParser.ParenthesizedContext it -> show(it.expr());
      case OssieExpressionParser.TypedLiteralContext it ->
          list(lower(it.typeName), it.STRING().getText());
      case OssieExpressionParser.BooleanLiteralContext it -> upper(it);
      case OssieExpressionParser.NullLiteralContext it -> upper(it);
      case OssieExpressionParser.CurrentDatetimeContext it -> list(lower(it.getStart()));
      case OssieExpressionParser.QualifiedNameContext it ->
          it.identifier().stream().map(Reference::show).collect(Collectors.joining("."));
      case OssieExpressionParser.FunctionCallContext it -> call(it);
      case OssieExpressionParser.SortItemContext it ->
          list(
              "sort",
              show(it.expr()),
              it.direction == null ? null : lower(it.direction),
              it.nulls == null ? null : "nulls_" + lower(it.nulls));
      case OssieExpressionParser.FrameBoundContext it -> bound(it);
      case OssieExpressionParser.CaseExprContext it ->
          list(
              "case",
              it.operand == null ? null : list("of", show(it.operand)),
              all(it.whenClause()),
              it.elseResult == null ? null : list("else", show(it.elseResult)));
      case OssieExpressionParser.WhenClauseContext it -> binary("when", it.condition, it.result);
      case OssieExpressionParser.CastExprContext it -> {
        var type = it.dataType();
        var numbers = type.NUMBER().stream().map(Object::toString);
        String target = show(type.identifier());
        String all = numbers.collect(Collectors.joining(" "));
        yield list(
            lower(it.getStart()),
            show(it.expr()),
            list("type", target, all.isEmpty() ? null : all));
      }
      case OssieExpressionParser.ExtractExprContext it ->
          list("extract", show(it.field), show(it.expr()));
      case OssieExpressionParser.PositionExprContext it -> list("position", all(it.expr()));
      default ->
          tree.getChildCount() == 1 && tree.getChild(0) instanceof ParserRuleContext only
              ? show(only)
              : tree.getText();
    };
  }

  static String upper(ParserRuleContext tree) {
    return tree.getText().toUpperCase(Locale.ROOT);
  }

  static String chain(
      ParserRuleContext left, Token op, ParserRuleContext right, Class<?> kind) {
    // A left operand in parentheses is another kind of context.
    String start = kind.isInstance(left) ? open(show(left)) : "(chain " + show(left);
    return start + " " + list(op.getText(), show(right)) + ")";
  }

  static String call(OssieExpressionParser.FunctionCallContext it) {
    String items = all(it.expr());
    var within = it.withinGroup();
    var filter = it.filterClause();
    return list(
        "call",
        show(it.name),
        it.STAR() == null ? null : "*",
        it.DISTINCT() == null ? null : "DISTINCT",
        items.isEmpty() ? null : items,
        within == null ? null : list("within_group", all(within.sortItem())),
        filter == null ? null : list("filter", show(filter.expr())),
        it.overClause() == null ? null : window(it.overClause()));
  }

  static String window(OssieExpressionParser.OverClauseContext it) {
    var frame = it.frameClause();
    return list(
        "over",
        it.expr().isEmpty() ? null : list("partition_by", all(it.expr())),
        it.sortItem().isEmpty() ? null : list("order_by", all(it.sortItem())),
        frame == null ? null : list(lower(frame.unit), all(frame.frameBound())));
  }

  static String bound(OssieExpressionParser.FrameBoundContext it) {
    String side = it.PRECEDING() == null ? "following" : "preceding";
    if (it.CURRENT() != null) {
      return "(current_row)";
    } else if (it.UNBOUNDED() != null) {
      return "(unbounded_" + side + ")";
    }
    return list(side, show(it.expr()));
  }
}
