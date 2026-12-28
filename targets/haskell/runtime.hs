{-# LANGUAGE CPP, ForeignFunctionInterface, ScopedTypeVariables #-}
-- The Devon runtime for Haskell. Devon puts the code of a program below
-- it. It has the same rules as devon-core and the Go runtime.
module Main (main) where

import Control.Exception
import Control.Monad (foldM, forever, unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Char (chr, digitToInt, isDigit, isHexDigit)
import Data.Bits (shiftL, testBit)
import Data.IORef (IORef, newIORef, readIORef, writeIORef)
import Data.List (intercalate, isInfixOf, isPrefixOf, isSuffixOf, nub, sortBy, stripPrefix)
import qualified Data.Text as Tx
import qualified Data.Text.Encoding as Te
import Data.Word (Word8)
import Foreign
import Foreign.C.Types
import GHC.IO.Handle.FD (fdToHandle)
import System.Environment (getArgs)
import System.Exit (exitWith, ExitCode (..))
import System.IO
import System.IO.Unsafe (unsafePerformIO)
import Text.Printf (printf)
import Prelude
import qualified Prelude as MP
-- The modules of bound functions: {imports}

-- A fault of the program: its text is the error.
newtype Fault = Fault String deriving Show

instance Exception Fault

-- The number units / 10^scale, with no zeros at the end of the fraction.
data Dec = Dec Integer Int deriving Eq

data Site = Site {kind :: String, hash :: String, sdata :: V}

-- The arguments of one call, the frame of the function around it, and
-- the function that made it, for Self.
data Frame = Top | Frame [V] Frame V

data V
  = I Integer
  | B Bool
  | T String
  | D Dec
  | M Dec String
  | Dy Integer
  | Tm Integer Integer
  | Du Integer
  | O String (Maybe V)
  | L [V]
  | Tu [V]
  | Cs Int V
  | Mp [(V, V)]
  | F Site (Frame -> IO V) Frame
  | Ty String
  | Rd Int String
  | P Int Int
  | No

day :: Integer
day = 86400000

h :: String -> String
h hex = Tx.unpack (Te.decodeUtf8 (B.pack (bytes hex)))
  where
    bytes (a : b : rest) = fromIntegral (digitToInt a * 16 + digitToInt b) : bytes rest
    bytes _ = []

-- The name of a type with the types inside it, like "Option<Int>".
ty :: String -> [String] -> String
ty "Tuple" inner = "(" ++ intercalate ", " inner ++ ")"
ty name [] = name
ty name inner = name ++ "<" ++ intercalate ", " inner ++ ">"

none :: V
none = O "None" Nothing

fits64 :: Integer -> Bool
fits64 x = x >= -(2 ^ (63 :: Int)) && x < 2 ^ (63 :: Int)

limit :: Integer
limit = 1 `shiftL` 127

fits128 :: Integer -> Bool
fits128 x = x >= -limit && x < limit

-- n / d as a whole number, rounded with mode.
divide :: Integer -> Integer -> String -> Integer
divide n d mode
  | up && (n < 0) == (d < 0) = whole + 1
  | up = whole - 1
  | otherwise = whole
  where
    (whole, r) = n `quotRem` d
    rest = abs r
    half = compare rest (abs d - rest)
    up = not (mode == "down" || half == LT) && not (mode == "half_even" && half == EQ && not (testBit whole 0))

normal :: Integer -> Int -> Dec
normal units scale
  | scale > 0 && units `rem` 10 == 0 = normal (units `quot` 10) (scale - 1)
  | otherwise = Dec units scale

make :: Integer -> Int -> Maybe Dec
make units scale = if fits128 units && s <= 38 then Just number else Nothing
  where number@(Dec _ s) = normal units scale

raised :: Dec -> Int -> Maybe Integer
raised (Dec units scale) to
  | to < scale || to - scale > 38 = Nothing
  | fits128 out = Just out
  | otherwise = Nothing
  where out = units * 10 ^ (to - scale)

decAdd :: Bool -> Dec -> Dec -> Maybe Dec
decAdd sub x@(Dec _ a) y@(Dec _ b) = do
  let to = max a b
  p <- raised x to
  q <- raised y to
  let total = if sub then p - q else p + q
  if fits128 total then make total to else Nothing

decMul :: Dec -> Dec -> Maybe Dec
decMul (Dec a s) (Dec b t) = if fits128 (a * b) then make (a * b) (s + t) else Nothing

decCmp :: Dec -> Dec -> Ordering
decCmp x@(Dec a s) y@(Dec b t) =
  -- A number that does not fit is further from zero than the other.
  case (raised x to, raised y to) of
    (Nothing, _) -> compare a 0
    (_, Nothing) -> compare 0 b
    (Just p, Just q) -> compare p q
  where to = max s t

decRound :: Int -> String -> Dec -> Dec
decRound places mode d@(Dec units scale)
  | scale <= places = d
  | otherwise = normal (divide units (10 ^ (scale - places)) mode) places

-- Both sides are made whole numbers first; Nothing if one does not fit.
decDiv :: Int -> String -> Dec -> Dec -> Maybe Dec
decDiv places mode (Dec a s) (Dec b t)
  | shift > 38 || shift < -38 || not (fits128 n) || not (fits128 m) = Nothing
  | otherwise = make (divide n m mode) places
  where
    shift = places + t - s
    n = a * 10 ^ max shift 0
    m = b * 10 ^ max (-shift) 0

showDec :: Dec -> String
showDec (Dec units scale)
  | scale == 0 = sign ++ text
  | otherwise = sign ++ take (length text - scale) text ++ "." ++ drop (length text - scale) text
  where
    raw = show (abs units)
    text = replicate (scale + 1 - length raw) '0' ++ raw
    sign = if units < 0 then "-" else ""

onlyDigits :: Bool -> String -> Bool
onlyDigits many text = not (many && null text) && all isDigit text

parseDec :: String -> Maybe Dec
parseDec text
  | not (onlyDigits True whole) || not (onlyDigits False fraction) = Nothing
  | point && null fraction || length fraction > 255 || units >= limit = Nothing
  | otherwise = make (if minus then -units else units) (length fraction)
  where
    minus = "-" `isPrefixOf` text
    number = if minus then drop 1 text else text
    (whole, after) = break (== '.') number
    point = not (null after)
    fraction = drop 1 after
    units = read ('0' : whole ++ fraction) :: Integer

toDays :: Integer -> Integer -> Integer -> Integer
toDays y month d = era * 146097 + inEra * 365 + inEra `div` 4 - inEra `div` 100 + inYear - 719468
  where
    year = if month <= 2 then y - 1 else y
    (era, inEra) = year `divMod` 400
    shifted = if month > 2 then month - 3 else month + 9
    inYear = (153 * shifted + 2) `div` 5 + d - 1

fromDays :: Integer -> (Integer, Integer, Integer)
fromDays all' = (year + era * 400 + (if month <= 2 then 1 else 0), month, inYear - (153 * part + 2) `div` 5 + 1)
  where
    (era, inEra) = (all' + 719468) `divMod` 146097
    year = (inEra - inEra `div` 1460 + inEra `div` 36524 - inEra `div` 146096) `div` 365
    inYear = inEra - (365 * year + year `div` 4 - year `div` 100)
    part = (5 * inYear + 2) `div` 153
    month = if part < 10 then part + 3 else part - 9

goodDate :: Integer -> Bool
goodDate days = toDays 1 1 1 <= days && days <= toDays 9999 12 31

-- A day the month does not have becomes its last day.
plusMonths :: Integer -> Integer -> Maybe V
plusMonths days months
  | not (fits64 all') || y < 1 || y > 9999 || not (goodDate out) = Nothing
  | otherwise = Just (Dy out)
  where
    (year, month, d) = fromDays days
    all' = year * 12 + month - 1 + months
    (y, m0) = all' `divMod` 12
    m = m0 + 1
    next = if m == 12 then toDays (y + 1) 1 1 else toDays y (m + 1) 1
    out = toDays y m (min d (next - toDays y m 1))

showDate :: Integer -> String
showDate days = printf "%04d-%02d-%02d" year month d where (year, month, d) = fromDays days

moment :: Integer -> Integer -> Maybe V
moment millis offset
  | fits64 local && offset > -24 * 60 && offset < 24 * 60 && goodDate (local `div` day) = Just (Tm millis offset)
  | otherwise = Nothing
  where local = millis + offset * 60000

showDateTime :: Integer -> Integer -> String
showDateTime millis offset =
  printf "%sT%02d:%02d:%02d" (showDate (local `div` day)) (seconds `div` 3600) (seconds `div` 60 `mod` 60) (seconds `mod` 60)
    ++ (if ms /= 0 then printf ".%03d" ms else "")
    ++ printf "%s%02d:%02d" (if offset < 0 then "-" else "+") (abs offset `div` 60) (abs offset `mod` 60)
  where
    local = millis + offset * 60000
    (seconds, ms) = (local `mod` day) `divMod` 1000

-- A whole number written with exactly these characters.
digits :: String -> Int -> Int -> Maybe Integer
digits text start end
  | end > length text || not (onlyDigits True part) = Nothing
  | otherwise = Just (read part)
  where part = take (end - start) (drop start text)

parseDate :: String -> Maybe Integer
parseDate text = do
  year <- digits text 0 4
  month <- digits text 5 7
  d <- digits text 8 10
  let days = toDays year month d
  if length text == 10 && text !! 4 == '-' && text !! 7 == '-' && fromDays days == (year, month, d) && goodDate days
    then Just days
    else Nothing

parseDateTime :: String -> Maybe V
parseDateTime text = do
  unless (length text >= 20) Nothing
  date <- parseDate (take 10 text)
  hour <- digits text 11 13
  minute <- digits text 14 16
  second <- digits text 17 19
  (ms, zone) <- if text !! 19 == '.' then (\m -> (m, drop 23 text)) <$> digits text 20 23 else Just (0, drop 19 text)
  offset <- case zone of
    "" -> Nothing
    "Z" -> Just 0
    _ -> do
      hours <- digits zone 1 3
      minutes <- digits zone 4 6
      unless (length zone == 6 && zone !! 3 == ':' && head zone `elem` "+-" && minutes < 60) Nothing
      Just (if head zone == '-' then -(hours * 60 + minutes) else hours * 60 + minutes)
  unless (text !! 10 == 'T' && text !! 13 == ':' && text !! 16 == ':' && hour < 24 && minute < 60 && second < 60) Nothing
  moment (date * day + ((hour * 60 + minute) * 60 + second) * 1000 + ms - offset * 60000) offset

parseDuration :: String -> Maybe V
parseDuration text = do
  unless ("s" `isSuffixOf` text) Nothing
  seconds <- parseDec (init text)
  millis <- raised seconds 3
  if fits64 millis then Just (Du millis) else Nothing

-- The text form of a value, the same as in the interpreter.
text' :: V -> String
text' value = case value of
  I n -> show n
  B b -> if b then "true" else "false"
  T t -> t
  D d -> showDec d
  M d c -> showDec d ++ " " ++ c
  Dy days -> showDate days
  Tm millis offset -> showDateTime millis offset
  Du millis -> showDec (normal millis 3) ++ "s"
  O tag Nothing -> tag
  O tag (Just v) -> tag ++ "(" ++ inner v ++ ")"
  L vs -> "[" ++ intercalate ", " (map inner vs) ++ "]"
  Tu vs -> "(" ++ intercalate ", " (map inner vs) ++ ")"
  Cs i v -> show i ++ "(" ++ inner v ++ ")"
  Mp ps -> "{" ++ intercalate ", " [inner k ++ ": " ++ inner v | (k, v) <- ps] ++ "}"
  F site _ _ -> "fn " ++ hash site
  Ty t -> t
  _ -> ""

-- Functions are equal when they are the same node.
equal :: V -> V -> Bool
equal a b = case (a, b) of
  (I x, I y) -> x == y
  (B x, B y) -> x == y
  (T x, T y) -> x == y
  (D x, D y) -> x == y
  (M x c, M y d) -> x == y && c == d
  (Dy x, Dy y) -> x == y
  (Tm x o, Tm y p) -> x == y && o == p
  (Du x, Du y) -> x == y
  (O x v, O y w) -> x == y && maybe True id (equal <$> v <*> w)
  (L xs, L ys) -> length xs == length ys && and (zipWith equal xs ys)
  (Tu xs, Tu ys) -> length xs == length ys && and (zipWith equal xs ys)
  (Cs i v, Cs j w) -> i == j && equal v w
  (Mp xs, Mp ys) -> equal (L (map fst xs)) (L (map fst ys)) && equal (L (map snd xs)) (L (map snd ys))
  (F x _ _, F y _ _) -> hash x == hash y
  _ -> False

less :: V -> V -> Bool
less a b = case (a, b) of
  (M x _, M y _) -> decCmp x y == LT
  (D x, D y) -> decCmp x y == LT
  (Dy x, Dy y) -> x < y
  (Tm x _, Tm y _) -> x < y
  (Du x, Du y) -> x < y
  (T x, T y) -> x < y
  (I x, I y) -> x < y
  _ -> False

int :: Integer -> Maybe V
int n = if fits64 n then Just (I n) else Nothing

-- The result, or Nothing if it does not fit in its type. a + b, or a - b.
add :: Bool -> V -> V -> Maybe V
add sub a b = case (a, b) of
  (M x c, M y _) -> (`M` c) <$> decAdd sub x y
  (Dy x, Dy y) -> Just (I (x - y))
  (Dy x, I y) -> let days = by x y in if goodDate days then Just (Dy days) else Nothing
  (Tm x _, Tm y _) -> Just (Du (x - y))
  (Tm x o, Du y) -> moment (by x y) o
  (Du x, Du y) -> if fits64 (by x y) then Just (Du (by x y)) else Nothing
  (D x, D y) -> D <$> decAdd sub x y
  (T x, T y) -> Just (T (x ++ y))
  (I x, I y) -> int (by x y)
  _ -> Nothing
  where by x y = if sub then x - y else x + y

-- A value of a type from its text form.
parse :: String -> String -> Maybe V
parse t value = case t of
  "Text" -> Just (T value)
  "Bool" -> if value == "true" then Just (B True) else if value == "false" then Just (B False) else Nothing
  "Int" ->
    let (sign, rest) = span (`elem` "+-") value
     in if length sign <= 1 && onlyDigits True rest then int ((if sign == "-" then negate else id) (read rest)) else Nothing
  "Decimal" -> D <$> parseDec value
  "Money" -> case break (== ' ') value of
    (amount, ' ' : currency) | length currency == 3 && all (`elem` ['A' .. 'Z']) currency -> (`M` currency) <$> parseDec amount
    _ -> Nothing
  "Date" -> Dy <$> parseDate value
  "DateTime" -> parseDateTime value
  "Duration" -> parseDuration value
  _ | any (`elem` "<(") t, Just (v, "") <- inside t value -> Just v
  _ -> Nothing

-- A value inside another one: text is quoted, so it can be read back.
inner :: V -> String
inner (T t) = "\"" ++ concatMap (\c -> if c `elem` "\"\\" then ['\\', c] else [c]) t ++ "\""
inner v = text' v

-- The types inside "List<A>" or "(A, B)": split at commas outside < > and ( ).
typeArgs :: String -> [String]
typeArgs t = go (0 :: Int) "" (init (drop 1 (dropWhile (`notElem` "<(") t)))
  where
    go _ acc [] = [reverse acc | not (null acc)]
    go 0 acc (',' : ' ' : rest) = reverse acc : go 0 "" rest
    go d acc (c : rest) = go (d + delta c) (c : acc) rest
    delta c
      | c `elem` "<(" = 1
      | c `elem` ">)" = -1
      | otherwise = 0

-- A value inside a compound text form and the rest of the text. Text
-- is quoted. Other simple values end before ",", ")", "]", "}" or, but
-- for DateTime, ":".
inside :: String -> String -> Maybe (V, String)
inside "Text" ('"' : s) = quoted "" s
  where
    quoted acc ('"' : rest) = Just (T (reverse acc), rest)
    quoted acc ('\\' : c : rest) | c `elem` "\"\\" = quoted (c : acc) rest
    quoted _ ('\\' : _) = Nothing
    quoted acc (c : rest) = quoted (c : acc) rest
    quoted _ [] = Nothing
inside "Text" _ = Nothing
inside t s
  | all (`notElem` "<(") t =
      let (word, rest) = break (`elem` (if t == "DateTime" then ",)]}" else ",)]}:")) s
       in (\v -> (v, rest)) <$> parse t word
  | "(" `isPrefixOf` t = do
      (vs, rest) <- items '(' ')' (\n -> if n < length types then Just (types !! n) else Nothing) s
      if length vs == length types then Just (Tu vs, rest) else Nothing
  | "Option<" `isPrefixOf` t = maybe (wrapped "Some" (head types) s) (\rest -> Just (none, rest)) (stripPrefix "None" s)
  | "Result<" `isPrefixOf` t = maybe (wrapped "Err" (types !! 1) s) Just (wrapped "Ok" (head types) s)
  | "Map<" `isPrefixOf` t = pairs (head types) (types !! 1) s
  | "Enum<" `isPrefixOf` t = do
      -- A case: its place, then its value in brackets: 1("a").
      let (number, rest) = span isDigit s
      i <- if number == "0" || take 1 number /= "0" && length number `elem` [1 .. 9] then Just (read number) else Nothing
      (O _ (Just v), after) <- if i < length types then wrapped "" (types !! i) rest else Nothing
      Just (Cs i v, after)
  | otherwise = (\(vs, rest) -> (L vs, rest)) <$> items '[' ']' (const (Just (head types))) s
  where
    types = typeArgs t

-- `{key: value, ...}`, with each key once and in order.
pairs :: String -> String -> String -> Maybe (V, String)
pairs keyType valueType ('{' : s) = go [] s
  where
    go ps ('}' : rest) = Just (Mp (reverse ps), rest)
    go ps rest = do
      after <- if null ps then Just rest else stripPrefix ", " rest
      (k, afterKey) <- inside keyType after
      (v, next) <- inside valueType =<< stripPrefix ": " afterKey
      if null ps || less (fst (head ps)) k then go ((k, v) : ps) next else Nothing
pairs _ _ _ = Nothing

-- `tag(value)`, as in Some(5).
wrapped :: String -> String -> String -> Maybe (V, String)
wrapped tag t s = do
  rest <- stripPrefix (tag ++ "(") s
  (v, after) <- inside t rest
  end <- stripPrefix ")" after
  Just (O tag (Just v), end)

-- Values between `open` and `close`, with ", " between them.
items :: Char -> Char -> (Int -> Maybe String) -> String -> Maybe ([V], String)
items open close typeAt (c : s) | c == open = go [] s
  where
    go vs (x : rest) | x == close = Just (reverse vs, rest)
    go vs rest = do
      after <- if null vs then Just rest else stripPrefix ", " rest
      t <- typeAt (length vs)
      (v, next) <- inside t after
      go (v : vs) next
items _ _ _ _ = Nothing

readArg :: String -> String -> IO V
readArg t value = maybe (throwIO (Fault ("argument \"" ++ value ++ "\" is not a value of type " ++ t))) pure (parse t value)

failAt :: Site -> String -> IO a
failAt site message = throwIO (Fault (kind site ++ " " ++ hash site ++ ": " ++ message))

-- Split by a separator that is not empty, as Go does.
splitOn :: String -> String -> [String]
splitOn by word = go word ""
  where
    go rest part
      | by `isPrefixOf` rest = reverse part : go (drop (length by) rest) ""
      | null rest = [reverse part]
      | otherwise = go (tail rest) (head rest : part)

strict :: Site -> [V] -> IO V
strict site inputs = case (kind site, inputs) of
  (k, _) | k `elem` ["Int", "Bool", "Text", "Decimal", "Date", "DateTime", "Duration"] -> pure (sdata site)
  ("None", _) -> pure none
  (k, [v]) | k `elem` ["Some", "Ok", "Err"] -> pure (O k (Just v))
  ("Money", [D d]) -> let T c = sdata site in pure (M d c)
  ("Not", [B b]) -> pure (B (not b))
  ("List", _) -> pure (L inputs)
  ("Tuple", _) -> pure (Tu inputs)
  ("Case", [v]) -> let I at = sdata site in pure (Cs (fromIntegral at) v)
  ("ToDecimal", [I n]) -> pure (D (Dec n 0))
  ("ToInt", [D (Dec units scale)])
    | scale > 0 -> failAt site "the number is not whole"
    | otherwise -> maybe (failAt site "the result does not fit in its type") pure (int units)
  ("Amount", [M d _]) -> pure (D d)
  ("Currency", [M _ c]) -> pure (T c)
  ("Field", [Tu items]) -> let I at = sdata site in pure (items !! fromIntegral at)
  ("Map", []) -> pure (Mp [])
  ("Put", [Mp ps, k, v]) ->
    let (before, rest) = span (\(x, _) -> less x k) ps
        after = case rest of
          (x, _) : more | not (less k x) -> more
          _ -> rest
     in pure (Mp (before ++ (k, v) : after))
  ("Lookup", [Mp ps, k]) -> pure $ case dropWhile (\(x, _) -> less x k) ps of
    (x, v) : _ | not (less k x) -> O "Some" (Just v)
    _ -> none
  ("Keys", [Mp ps]) -> pure (L (map fst ps))
  ("Sort", [L vs])
    | length (nub [c | M _ c <- vs]) > 1 -> failAt site "the two amounts have different currencies"
    | otherwise -> pure (L (sortBy (\a b -> if less a b then LT else if less b a then GT else EQ) vs))
  ("Size", [L items]) -> pure (I (fromIntegral (length items)))
  ("Get", [L items, I at]) -> pure (if at < 0 || at >= fromIntegral (length items) then none else O "Some" (Just (items !! fromIntegral at)))
  ("Append", [L items, v]) -> pure (L (items ++ [v]))
  ("Split", [T word, T by]) -> pure (L (map T (if null by then map (: []) word else splitOn by word)))
  ("Join", [L parts, T by]) -> pure (T (intercalate by [p | T p <- parts]))
  ("Show", [v]) -> pure (T (text' v))
  ("Parse", [T word]) -> let Ty t = sdata site in pure (maybe none (O "Some" . Just) (parse t word))
  ("Length", [T word]) -> pure (I (fromIntegral (length word)))
  ("Contains", [T word, T part]) -> pure (B (part `isInfixOf` word))
  ("Slice", [T word, I from, I to]) ->
    let size = fromIntegral (length word)
        start = min (max from 0) size
        end = min (max to start) size
     in pure (T (take (fromIntegral (end - start)) (drop (fromIntegral start) word)))
  ("DateOf", [Tm millis offset]) -> pure (Dy ((millis + offset * 60000) `div` day))
  ("Weekday", [Dy days]) -> pure (I ((days + 3) `mod` 7 + 1))
  ("Year", [Dy days]) -> let (y, _, _) = fromDays days in pure (I y)
  ("Month", [Dy days]) -> let (_, m, _) = fromDays days in pure (I m)
  ("Day", [Dy days]) -> let (_, _, d) = fromDays days in pure (I d)
  ("Round", [M d c]) -> let Rd places mode = sdata site in pure (M (decRound places mode d) c)
  ("Round", [D d]) -> let Rd places mode = sdata site in pure (D (decRound places mode d))
  ("Equal", [a, b]) -> pure (B (equal a b))
  (k, [M _ c, M _ d]) | c /= d && k /= "Div" && k /= "Mul" -> failAt site "the two amounts have different currencies"
  ("Less", [a, b]) -> pure (B (less a b))
  ("Div", [_, I 0]) -> failAt site "division by zero"
  ("Div", [_, D (Dec 0 _)]) -> failAt site "division by zero"
  (k, [a, b]) -> maybe (failAt site "the result does not fit in its type") pure $ case (k, a, b) of
    ("Div", I x, I y) -> let Rd _ mode = sdata site in int (divide x y mode)
    ("Div", D x, D y) -> let Rd places mode = sdata site in D <$> decDiv places mode x y
    ("Div", M x c, D y) -> let Rd places mode = sdata site in (`M` c) <$> decDiv places mode x y
    ("Mul", I x, I y) -> int (x * y)
    ("Mul", D x, D y) -> D <$> decMul x y
    ("Mul", M x c, D y) -> (`M` c) <$> decMul x y
    ("AddMonths", Dy x, I y) -> plusMonths x y
    _ -> add (k == "Sub") a b
  _ -> failAt site "no rule"

truth :: V -> Bool
truth (B b) = b
truth _ = False

frameArgs :: Frame -> Int -> [V]
frameArgs (Frame args _ _) 0 = args
frameArgs (Frame _ outer _) depth = frameArgs outer (depth - 1)
frameArgs Top _ = []

param :: Site -> Frame -> IO V
param site env = let P depth at = sdata site in pure (frameArgs env depth !! at)

-- Self: the function value that made the frame at this depth.
me :: Site -> Frame -> IO V
me site env = let P depth _ = sdata site in pure (made env depth)
  where
    made (Frame _ _ f) 0 = f
    made (Frame _ outer _) d = made outer (d - 1)
    made Top _ = No

-- How many calls can be inside each other, as in the interpreter.
deep :: Int
deep = 1000

{-# NOINLINE calls #-}
calls :: IORef Int
calls = unsafePerformIO (newIORef 0)

call :: V -> [V] -> IO V
call f@(F site code env) args = do
  n <- readIORef calls
  unless (n < deep) (failAt site "the calls go too deep")
  writeIORef calls (n + 1)
  code (Frame args env f) `finally` writeIORef calls n
call _ _ = throwIO (Fault "not a function")

-- Match: only the branch of the case that happened runs.
pick :: V -> IO V -> IO V -> IO V
pick (O "None" _) _ second = second
pick (O tag (Just v)) first second = do
  branch <- if tag == "Some" || tag == "Ok" then first else second
  call branch [v]
pick _ _ second = second

-- Switch: only the function of the case runs.
choose :: V -> [Frame -> IO V] -> Frame -> IO V
choose (Cs i v) branches e = (branches !! i) e >>= \f -> call f [v]
choose _ _ _ = throwIO (Fault "not a case")

-- Loop: the body gets the value so far and the step, from 0.
repeat' :: V -> V -> V -> IO V
repeat' (I count) start body = foldM (\value step -> call body [value, I step]) start [0 .. count - 1]
repeat' _ start _ = pure start

-- Fold: the body gets the value so far and each item.
fold :: V -> V -> V -> IO V
fold (L items) start body = foldM (\value item -> call body [value, item]) start items
fold _ start _ = pure start

-- An external node bound to a Haskell function. ghc checks its type when
-- it builds. An exception is an Err for Result<T, Text>, else a fault.
bound :: Site -> String -> IO V -> IO V
bound site result run = do
  got <- try (run >>= \v -> evaluate (length (text' v)) >> pure v)
  case got of
    Right v -> pure v
    Left (error' :: SomeException)
      | Just (Fault _) <- fromException error' -> throwIO error'
      | "Result<" `isPrefixOf` result && ", Text>" `isSuffixOf` result -> pure (O "Err" (Just (T (displayException error'))))
      | otherwise -> failAt site ("the bound function failed: " ++ displayException error')

arg :: Int -> Frame -> V
arg at env = frameArgs env 0 !! at

asInt :: Num n => V -> n
asInt (I n) = fromInteger n
asInt _ = 0

asBool :: V -> Bool
asBool (B b) = b
asBool _ = False

asText :: V -> String
asText (T t) = t
asText _ = ""

asOption :: (V -> a) -> V -> Maybe a
asOption f (O _ (Just v)) = Just (f v)
asOption _ _ = Nothing

toInt :: Integral n => n -> V
toInt n = if fits64 (toInteger n) then I (toInteger n) else throw (ErrorCall (show (toInteger n) ++ " does not fit in Int"))

toBool :: Bool -> V
toBool = B

toText :: String -> V
toText = T

toOption :: (a -> V) -> Maybe a -> V
toOption f = maybe none (O "Some" . Just . f)

toResult :: (a -> V) -> (String -> V) -> Either String a -> V
toResult _ g (Left e) = O "Err" (Just (g e))
toResult f _ (Right v) = O "Ok" (Just (f v))

-- Read the arguments by the types of the parameters, run, give the text.
run :: [String] -> (Frame -> IO V) -> [String] -> IO (Either String String)
run params program args = do
  got <- try $ do
    values <- sequence (zipWith readArg params args)
    value <- program Top
    out <- case value of
      F {} -> call value values
      _ -> pure value
    let line = text' out
    _ <- evaluate (length line)
    pure line
  pure (either (\(Fault message) -> Left message) Right got)

say :: Handle -> String -> IO ()
say handle line = B.hPut handle (Te.encodeUtf8 (Tx.pack (line ++ "\n")))

runMain :: [String] -> (Frame -> IO V) -> IO ()
runMain params program = do
  args <- getArgs
  got <- run params program args
  case got of
    Right line -> say stdout line
    Left message -> say stderr message >> exitWith (ExitFailure 1)

-- The test kit: one line for each case, a result or an error, with a
-- back slash and a new line written as two characters.
kit :: [([String], Frame -> IO V, [String])] -> IO ()
kit cases = mapM_ one cases
  where
    one (params, program, args) = do
      got <- run params program args
      say stdout (concatMap escape (either ("error: " ++) id got))
    escape '\\' = "\\\\"
    escape '\n' = "\\n"
    escape c = [c]

type Route = (String, String, [String], Bool, Frame -> IO V, [String])

-- Answer one web request: the status and the text.
respond :: [Route] -> String -> String -> [(String, String)] -> String -> IO (Int, String)
respond [] method path _ _ = pure (404, "no route for " ++ method ++ " " ++ path)
respond ((want, pattern, keys, hasBody, handler, types) : rest) method path query body
  | want /= method || length parts /= length got || not (and (zipWith fits parts got)) = respond rest method path query body
  | otherwise = case [key | key <- keys, lookup key query == Nothing] of
      key : _ -> pure (400, "the query value \"" ++ key ++ "\" is missing")
      [] -> do
        let values = [g | (p, g) <- zip parts got, p == "{}"] ++ [v | key <- keys, Just v <- [lookup key query]] ++ [body | hasBody]
        -- A value that cannot be read is a 400; a program error is a 500.
        read' <- try (sequence (zipWith readArg types values))
        case read' of
          Left (Fault message) -> pure (400, message)
          Right args -> do
            got' <- try (handler Top >>= \f -> call f args >>= \v -> evaluate (length (text' v)) >> pure v)
            pure $ case got' of
              Left (Fault message) -> (500, message)
              -- Nothing is a 404; an error value is a 400.
              Right (O "None" _) -> (404, "not found")
              Right (O tag (Just v)) -> (if tag == "Err" then 400 else 200, text' v)
              Right v -> (200, text' v)
  where
    parts = splitOn "/" pattern
    got = splitOn "/" path
    fits p g = (p == "{}" && not (null g)) || p == g

unescape :: Bool -> String -> String
unescape plus text = Tx.unpack (Te.decodeUtf8With (\_ _ -> Just '?') (B.pack (go text)))
  where
    go ('%' : a : b : rest) | isHexDigit a && isHexDigit b = fromIntegral (digitToInt a * 16 + digitToInt b) : go rest
    go ('+' : rest) | plus = 32 : go rest
    go (c : rest) = map fromIntegral (B.unpack (Te.encodeUtf8 (Tx.singleton c))) ++ go rest
    go [] = []

foreign import ccall unsafe "socket" c_socket :: CInt -> CInt -> CInt -> IO CInt
foreign import ccall unsafe "setsockopt" c_setsockopt :: CInt -> CInt -> CInt -> Ptr CInt -> CUInt -> IO CInt
foreign import ccall unsafe "bind" c_bind :: CInt -> Ptr Word8 -> CUInt -> IO CInt
foreign import ccall unsafe "listen" c_listen :: CInt -> CInt -> IO CInt
foreign import ccall safe "accept" c_accept :: CInt -> Ptr Word8 -> Ptr CUInt -> IO CInt
foreign import ccall unsafe "getsockname" c_getsockname :: CInt -> Ptr Word8 -> Ptr CUInt -> IO CInt

-- A small HTTP/1.1 server for this machine only, on the C socket calls,
-- as base has no sockets.
serve :: [Route] -> IO ()
serve routes = do
  [port] <- getArgs
#ifdef darwin_HOST_OS
  let (stream, level, reuse, header) = (1, 0xffff, 4, [16, 2])
#else
  let (stream, level, reuse, header) = (1, 1, 2, [2, 0])
#endif
  server <- c_socket 2 stream 0
  with (1 :: CInt) $ \yes -> void (c_setsockopt server level reuse yes 4)
  allocaBytes 16 $ \address -> do
    let p = read port :: Int
    pokeArray address (header ++ [fromIntegral (p `div` 256), fromIntegral (p `mod` 256), 127, 0, 0, 1] ++ replicate 8 0)
    status <- c_bind server address 16
    unless (status == 0) (say stderr "cannot listen" >> exitWith (ExitFailure 1))
    _ <- c_listen server 16
    with 16 $ \size -> void (c_getsockname server address size)
    [high, low] <- peekArray 2 (address `plusPtr` 2) :: IO [Word8]
    say stdout ("listening on http://127.0.0.1:" ++ show (fromIntegral high * 256 + fromIntegral low :: Int))
  hFlush stdout
  forever $ do
    client <- c_accept server nullPtr nullPtr
    handle <- fdToHandle (fromIntegral client)
    hSetBinaryMode handle True
    answer handle `finally` hClose handle
  where
    answer handle = do
      headLines <- readHead handle
      let first = words (if null headLines then "" else head headLines)
          length' = sum [read (dropWhile (== ' ') (drop 15 l)) | l <- headLines, map lower (take 15 l) == "content-length:"] :: Int
          (method, target) = case first of
            m : t : _ -> (m, t)
            _ -> ("", "/")
          (rawPath, rawQuery) = break (== '?') target
          query = [(unescape True k, unescape True (drop 1 v)) | pair <- splitOn "&" (drop 1 rawQuery), not (null pair), let (k, v) = break (== '=') pair]
      body <- B.hGet handle length'
      (status, text) <- respond routes method (unescape False rawPath) query (Tx.unpack (Te.decodeUtf8 body))
      let bytes = Te.encodeUtf8 (Tx.pack text)
      B.hPut handle (C.pack ("HTTP/1.1 " ++ show status ++ " Devon\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: " ++ show (B.length bytes) ++ "\r\nConnection: close\r\n\r\n"))
      B.hPut handle bytes
    readHead handle = do
      line <- filter (/= '\r') . C.unpack <$> B.hGetLine handle
      if null line then pure [] else (line :) <$> readHead handle
    lower c = if c >= 'A' && c <= 'Z' then chr (fromEnum c + 32) else c
