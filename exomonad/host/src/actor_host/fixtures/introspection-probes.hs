import qualified Tidepool.Introspection as I
queryTag error = case error of
  I.UnknownIdentifier _ -> "UnknownIdentifier"
  I.AmbiguousIdentifier _ _ -> "AmbiguousIdentifier"
  I.UnknownModule _ -> "UnknownModule"
  I.UnsupportedDeclaration _ -> "UnsupportedDeclaration"
  I.CompilerUnavailable _ -> "CompilerUnavailable"
  I.ScopeChanged _ _ -> "ScopeChanged"
  I.ExpressionRejected _ -> "ExpressionRejected"
describe detail =
  let resolved = I.inspectedIdentifier detail
      identity = I.identifierModule resolved <> "|" <> I.identifierName resolved <> "|" <> tshow (I.identifierNamespace resolved)
  in case I.identifierDeclaration detail of
       I.ValueDeclaration expression -> "value|" <> identity <> "|"
         <> tshow (length (I.typeVariables expression)) <> "|"
         <> tshow (length (I.typeConstraints expression)) <> "|"
         <> tshow (not (T.null (I.typeCanonical expression)))
       I.DataDeclaration parameters constructors -> "data|" <> identity <> "|" <> tshow (length parameters) <> "|" <> tshow (length constructors)
       I.NewtypeDeclaration parameters constructor -> "newtype|" <> identity <> "|" <> tshow (length parameters) <> "|" <> I.identifierName (I.constructorRef constructor)
       I.TypeSynonymDeclaration parameters expression -> "synonym|" <> identity <> "|" <> tshow (length parameters) <> "|" <> I.typeCanonical expression
       I.ClassDeclaration parameters superclasses methods -> "class|" <> identity <> "|" <> tshow (length parameters) <> "|" <> tshow (length superclasses) <> "|" <> tshow (length methods)
       I.ConstructorDeclaration parent constructor -> "constructor|" <> identity <> "|" <> I.identifierModule parent <> "|" <> I.identifierName parent
       I.RecordSelectorDeclaration parent expression -> "selector|" <> identity <> "|" <> I.typeCanonical expression
probe label query = do
  result <- I.info query
  case result of
    Left error -> display (label <> "|refused|" <> queryTag error)
    Right detail -> display (label <> "|" <> describe detail)
probe "readFile" (I.NameQuery I.CurrentScope I.ValueName "readFile")
probe "wrongName" (I.NameQuery I.CurrentScope I.ValueName "readFilePath")
probe "wrongKind" (I.NameQuery (I.PublicModule "Tidepool.Introspection") I.TypeName "IdentifierInfo")
