{-# LANGUAGE GADTs #-}
{-# LANGUAGE OverloadedStrings #-}
-- | A mount compiles one descriptor and its retained typed decoder together.
-- Version 1 uses globally unique field occurrences fN and option IDs oN local
-- to a field. Drafts are flat objects; inactive branches contribute no errors.
module Tidepool.Form.Wire
  ( PreparedForm, prepareForm, formDescriptor, decodeSubmission, answerView, encodeErrors ) where
import Prelude
import qualified Data.List.NonEmpty as NE
import Data.Text (Text)
import qualified Data.Text as T
import qualified Data.Map.Strict as Map
import Tidepool.Aeson.Value
import Tidepool.Aeson.FromJSON (FromJSON, Result(..), fromJSON)
import Tidepool.Form.Algebra
import Tidepool.View.Types
import Tidepool.View.Wire (encodeView)
import Tidepool.Inspection.Tree (renderTree)

data PreparedForm a = PreparedForm Value (Value -> Either [ValidationError] a)
  (Value -> View) (Value -> [Text])

data Offered a = Offered { offeredId :: Text, offeredValue :: a }
data CompiledBranch a = CompiledBranch { branchOption :: Option (Form a), branchForm :: PreparedForm a }

offer :: [a] -> [Offered a]
offer = zipWith (Offered . optionId) [0..]

selectOption :: Text -> [Offered a] -> Value -> Either [ValidationError] (Offered a)
selectOption field offered (String key) = case [entry | entry <- offered, offeredId entry == key] of
  [entry] -> Right entry
  _ -> Left [ValidationError (Just field) "Unknown option identity"]
selectOption field _ _ = Left [ValidationError (Just field) "Expected an option identity"]

selectMany :: Text -> [Offered a] -> Value -> Either [ValidationError] [Offered a]
selectMany field offered (Array values) = do
  selected <- traverse (selectOption field offered) values
  if length selected == length (unique (map offeredId selected)) then Right selected
  else Left [ValidationError (Just field) "An option was selected more than once"]
selectMany field _ _ = Left [ValidationError (Just field) "Expected a list of option identities"]

inOfferedOrder :: [Offered a] -> [Offered a] -> [Offered a]
inOfferedOrder offered selected =
  let selectedIds = map offeredId selected
  in [entry | entry <- offered, offeredId entry `elem` selectedIds]

formDescriptor :: PreparedForm a -> Value
formDescriptor (PreparedForm v _ _ _) = object ["version" .= (1::Int), "root" .= v]
decodeSubmission :: PreparedForm a -> Value -> Either [ValidationError] a
decodeSubmission (PreparedForm _ decode _ _) draft@(Object _) = decode draft
decodeSubmission _ _ = Left [ValidationError Nothing "Expected an object of control values"]
answerView :: PreparedForm a -> Value -> View
answerView (PreparedForm _ _ render _) = render
encodeErrors :: [ValidationError] -> Value
encodeErrors es = toJSON [object ["field" .= errorField e, "message" .= errorMessage e] | e <- es]

prepareForm :: Form a -> PreparedForm a
prepareForm = fst . compile 0

compile :: Int -> Form a -> (PreparedForm a, Int)
compile n (Pure a) = (PreparedForm (object ["kind" .= ("pure"::Text)]) (const (Right a)) (const (Column [])) (const []),n)
compile n (Apply ff fa) =
  let (PreparedForm vf df rf kf, n') = compile n ff
      (PreparedForm va da ra ka, n'') = compile n' fa
      decode v = applyResults (df v) (da v)
  in (PreparedForm (object ["kind" .= ("group"::Text),"children" .= [vf,va]]) decode (\v -> Column [rf v,ra v]) (\v -> kf v ++ ka v),n'')
compile n (Input label control) =
  let key = fieldId n
      result = case control of
        TextControl seed -> prepareInput "text" key label seed
        IntControl seed -> prepareInteger key label seed
        NumberControl seed -> prepareNumber key label seed
        SliderControl lower upper seed -> prepareSlider key label lower upper seed
        BoolControl seed -> prepareInput "bool" key label seed
  in (result,n+1)
compile n (Choice label options initial) =
  let key = fieldId n
      offered = offer (NE.toList options)
      selected v = readField key v >>= selectOption key offered
      decode v = optionValue . offeredValue <$> selected v
      render v = case selected v of
        Right entry -> Caption (optionView (offeredValue entry)) label
        Left _ -> Column []
  in (PreparedForm (selection "choice" key label offered (fmap optionId initial)) decode render (const [key]),n+1)
compile n (Many label options initial) =
  let key = fieldId n
      offered = offer options
      active v = inOfferedOrder offered <$> (readField key v >>= selectMany key offered)
      decode v = map (optionValue . offeredValue) <$> active v
      render v = case active v of
        Right selected -> Caption (Column [optionView (offeredValue entry) | entry <- selected]) label
        Left _ -> Column []
  in (PreparedForm (selection "many" key label offered (map optionId initial)) decode render (const [key]),n+1)
compile n (Alternatives label options initial) =
  let key = fieldId n
      (compiled,next) = compileBranches (n+1) (NE.toList options)
      descriptor = object ["kind" .= ("alternatives"::Text), "id" .= key, "label" .= label,
        "initial" .= fmap optionId initial, "options" .= map branchOptionDescriptor compiled]
      selected v = offeredValue <$> (readField key v >>= selectOption key compiled)
      decode v = do
        branch <- selected v
        let PreparedForm _ d _ _ = branchForm branch
        d v
      render v = case selected v of
        Right branch -> let PreparedForm _ _ r _ = branchForm branch
          in Column [Caption (optionView (branchOption branch)) label,r v]
        Left _ -> Column []
      keys v = key : case selected v of
        Right branch -> let PreparedForm _ _ _ k = branchForm branch in k v
        Left _ -> []
  in (PreparedForm descriptor decode render keys,next)
compile n (AlternativesMany label options) =
  let key = fieldId n
      (compiled,next) = compileBranches (n+1) options
      descriptor = object ["kind" .= ("alternatives_many"::Text), "id" .= key, "label" .= label,
        "initial" .= ([] :: [Text]), "options" .= map branchOptionDescriptor compiled]
      active v = inOfferedOrder compiled <$> (readField key v >>= selectMany key compiled)
      decode v = do
        ps <- active v
        foldr (applyResults . fmap (:)) (Right [])
          [d v | entry <- ps, let PreparedForm _ d _ _ = branchForm (offeredValue entry)]
      render v = case active v of
        Right ps -> Caption (Column [Column [optionView o,r v]
          | entry <- ps, let branch = offeredValue entry
          , let o = branchOption branch, let PreparedForm _ _ r _ = branchForm branch]) label
        Left _ -> Column []
      keys v = key : either (const []) (concatMap (\entry ->
        let PreparedForm _ _ _ k = branchForm (offeredValue entry) in k v)) (active v)
  in (PreparedForm descriptor decode render keys,next)
compile n (Present view) = (PreparedForm (object ["kind" .= ("view"::Text),"presentation" .= encodeView 8192 view]) (const (Right ())) (const view) (const []),n)
compile n (Section label child) =
  let (PreparedForm v d r k,next) = compile n child
  in (PreparedForm (object ["kind" .= ("section"::Text),"title" .= label,"child" .= v]) d (\x -> Caption (r x) label) k,next)
compile n (Refine global check child) =
  let (PreparedForm v d r k,next) = compile n child
      decode x = do
        a <- d x
        case check a of
          Right b -> Right b
          Left messages -> Left [ValidationError (localField x) message | message <- messages]
      localField x = if global then Nothing else case k x of [key] -> Just key; _ -> Nothing
  in (PreparedForm v decode r k,next)

compileBranches :: Int -> [Option (Form a)] -> ([Offered (CompiledBranch a)],Int)
compileBranches n = go n 0
  where
    go current _ [] = ([],current)
    go current ordinal (o:os) =
      let (p,next) = compile current (optionValue o)
          (ps,final) = go next (ordinal+1) os
      in (Offered (optionId ordinal) (CompiledBranch o p):ps,final)

branchOptionDescriptor :: Offered (CompiledBranch a) -> Value
branchOptionDescriptor entry =
  let branch = offeredValue entry
      o = branchOption branch
      PreparedForm v _ _ _ = branchForm branch
  in object ["id" .= offeredId entry, "label" .= optionLabel o,
    "presentation" .= encodeView 8192 (optionView o), "form" .= v]

applyResults :: Either [ValidationError] (a->b) -> Either [ValidationError] a -> Either [ValidationError] b
applyResults (Right f) (Right a) = Right (f a)
applyResults (Left a) (Left b) = Left (a++b)
applyResults (Left a) _ = Left a
applyResults _ (Left b) = Left b
readField :: Text -> Value -> Either [ValidationError] Value
readField key (Object fields) = maybe (Left [ValidationError (Just key) "A value is required"]) Right (Map.lookup key fields)
readField _ _ = Left [ValidationError Nothing "Expected an object of control values"]
fieldId, optionId :: Int -> Text
fieldId n = "f" <> T.pack (show n)
optionId n = "o" <> T.pack (show n)
selection :: ToJSON initial => Text -> Text -> Text -> [Offered (Option a)] -> initial -> Value
selection kind key label options initial = object ["kind" .= kind, "id" .= key, "label" .= label, "initial" .= initial,
  "options" .= [object ["id" .= offeredId entry,"label" .= optionLabel o,"presentation" .= encodeView 8192 (optionView o)]
    | entry <- options, let o = offeredValue entry]]
optionLabel :: Option a -> Text
optionLabel o = let (rendered,_,_) = renderTree 512 (viewTree (optionView o)) in rendered
scalarText :: Value -> Text
scalarText (String t) = t
scalarText (Number n) = T.pack (show n)
scalarText (Bool True) = "True"
scalarText (Bool False) = "False"
scalarText Null = ""
scalarText _ = ""
unique :: Eq a => [a] -> [a]
unique = foldr (\x xs -> if x `elem` xs then xs else x:xs) []

prepareInput :: (ToJSON a, FromJSON a) => Text -> Text -> Text -> Maybe a -> PreparedForm a
prepareInput kind key label seed = PreparedForm
  (object ["kind" .= kind,"id" .= key,"label" .= label,"initial" .= seed])
  (\v -> do
    value <- readField key v
    case fromJSON value of
      Success a -> Right a
      Error message -> Left [ValidationError (Just key) (T.pack message)])
  (\v -> Caption (PlainText (either (const "") scalarText (readField key v))) label)
  (const [key])

prepareNumber :: Text -> Text -> Maybe Double -> PreparedForm Double
prepareNumber key label seed =
  let PreparedForm v decode render keys = prepareInput "number" key label seed
      finite draft = do
        value <- decode draft
        if isNaN value || isInfinite value then Left [ValidationError (Just key) "Number must be finite"]
        else Right value
  in PreparedForm v finite render keys

-- Decimal text avoids a browser floating-point round-trip. Parse as Integer
-- first: Read Int may wrap before a caller could check the original bounds.
prepareInteger :: Text -> Text -> Maybe Int -> PreparedForm Int
prepareInteger key label seed = PreparedForm
  (object ["kind" .= ("int" :: Text),"id" .= key,"label" .= label,"initial" .= fmap (T.pack . show) seed])
  (\draft -> readField key draft >>= parse)
  (\draft -> Caption (PlainText (either (const "") scalarText (readField key draft))) label)
  (const [key])
  where
    bad message = Left [ValidationError (Just key) message]
    parse (String lexeme)
      | decimal (T.unpack lexeme) = case reads (T.unpack lexeme) :: [(Integer,String)] of
          [(value,"")]
            | value < toInteger (minBound :: Int) || value > toInteger (maxBound :: Int) -> bad "Integer is outside Int bounds"
            | otherwise -> Right (fromInteger value)
          _ -> bad "Expected a decimal integer"
      | otherwise = bad "Expected a decimal integer"
    parse _ = bad "Expected a decimal integer as text"
    decimal ('-':digits) = unsigned digits
    decimal digits = unsigned digits
    unsigned [] = False
    unsigned digits = all (\c -> c >= '0' && c <= '9') digits

prepareSlider :: Text -> Text -> Double -> Double -> Double -> PreparedForm Double
prepareSlider key label lower upper seed =
  let PreparedForm _ decode render keys = prepareNumber key label (Just seed)
      descriptor = object ["kind" .= ("slider" :: Text), "id" .= key, "label" .= label,
        "minimum" .= lower, "maximum" .= upper, "initial" .= seed]
      bounded draft = do
        value <- decode draft
        if value < lower || value > upper then Left [ValidationError (Just key) "Slider value is outside its bounds"]
        else Right value
  in PreparedForm descriptor bounded render keys
